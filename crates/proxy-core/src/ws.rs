use crate::ProxyError;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::sync::{Mutex, OnceLock};
use std::time::Duration;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::sync::mpsc;
use tokio::time::timeout;

const MAX_WS_FRAME_SIZE: u64 = 16 * 1024 * 1024;
const WS_MASK_CHUNK_BYTES: usize = 16 * 1024;

/// Marker prefix used to tag `ProxyError::Other` messages produced by the
/// WS frame parser (`try_parse_ws_frame`, surfaced through
/// [`read_ws_frame`]) for genuine RFC 6455 protocol violations (reserved
/// opcode, fragmented/oversized control frame, oversized payload, RSV bit
/// set without a negotiated extension, ...).
///
/// Read timeouts and clean EOF surface through different paths and do NOT
/// carry this marker, so the relay can distinguish them via
/// [`is_ws_protocol_error`].
const WS_PROTOCOL_ERROR_MARKER: &str = "ws protocol error:";

/// Build a tagged WS protocol-error so the relay can answer Close(1002).
fn ws_protocol_error(msg: impl Into<String>) -> ProxyError {
    ProxyError::Other(format!("{WS_PROTOCOL_ERROR_MARKER} {}", msg.into()))
}

/// Returns true when the error represents a clean stream EOF, i.e. the peer
/// closed the connection without framing a protocol violation. The relay
/// treats this as a normal end of the connection (no Close(1002) answer).
///
/// `read_exact` reports EOF as `std::io::ErrorKind::UnexpectedEof`; that error
/// is propagated by [`read_ws_frame`] as `ProxyError::IoError`.
pub fn is_clean_eof(err: &ProxyError) -> bool {
    match err {
        ProxyError::IoError(io) => io.kind() == std::io::ErrorKind::UnexpectedEof,
        _ => false,
    }
}

/// Returns true when the error is a genuine RFC 6455 protocol violation
/// produced by the WS frame parser (e.g. reserved opcode, fragmented/oversized
/// control frame, oversized payload, RSV bit set). Per RFC 6455 §7.4.1 the
/// relay must answer such a violation with a Close frame carrying status
/// code 1002 before dropping the connection.
///
/// Read timeouts (which become `ProxyError::Other("...timed out...")`) and
/// clean EOF are NOT protocol errors.
pub fn is_ws_protocol_error(err: &ProxyError) -> bool {
    matches!(err, ProxyError::Other(msg) if msg.starts_with(WS_PROTOCOL_ERROR_MARKER))
}

// ---------------------------------------------------------------------------
// WebSocket frame types
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum WsOpcode {
    Continuation = 0,
    Text = 1,
    Binary = 2,
    Close = 8,
    Ping = 9,
    Pong = 10,
}

impl WsOpcode {
    /// Map a raw opcode nibble to a `WsOpcode`. Reserved opcodes (3-7, 11-15)
    /// fall back to `Binary` — callers MUST reject them first (see
    /// `try_parse_ws_frame`, which fails the connection per RFC 6455 §5.2).
    /// Kept crate-private so no new caller can skip that validation.
    pub(crate) fn from_u8(v: u8) -> Self {
        match v {
            0 => WsOpcode::Continuation,
            1 => WsOpcode::Text,
            2 => WsOpcode::Binary,
            8 => WsOpcode::Close,
            9 => WsOpcode::Ping,
            10 => WsOpcode::Pong,
            _ => WsOpcode::Binary,
        }
    }

    pub fn label(&self) -> &'static str {
        match self {
            WsOpcode::Continuation => "continuation",
            WsOpcode::Text => "text",
            WsOpcode::Binary => "binary",
            WsOpcode::Close => "close",
            WsOpcode::Ping => "ping",
            WsOpcode::Pong => "pong",
        }
    }

    pub fn is_control(&self) -> bool {
        matches!(self, WsOpcode::Close | WsOpcode::Ping | WsOpcode::Pong)
    }
}

#[derive(Debug, Clone)]
pub struct WsFrame {
    pub fin: bool,
    pub opcode: WsOpcode,
    pub mask: bool,
    pub payload: Vec<u8>,
}

// ---------------------------------------------------------------------------
// Message reassembly (M1)
//
// A WebSocket message may be split across multiple frames: one start frame
// (opcode Text/Binary, FIN=0) followed by zero or more Continuation frames
// (opcode Continuation) and a final frame with FIN=1. Decoding each fragment
// independently as UTF-8 fails whenever a multibyte code point straddles a
// fragment boundary, and even on success it surfaces a partial fragment as if
// it were a complete message. `WsMessageAssembler` accumulates fragments per
// direction and emits a single `WsMessageData` for the whole message once the
// FIN frame arrives (control frames are never fragmented and pass through
// one-frame-per-message as before).
// ---------------------------------------------------------------------------

/// Cap on how many bytes a reassembled message may accumulate before we stop
/// buffering. Matches the captured-body ceiling used elsewhere; protects the
/// relay from a peer that fragments forever.
const MAX_REASSEMBLED_MESSAGE_BYTES: usize = 20 * 1024 * 1024;

/// State for reassembling a fragmented WebSocket message on one direction.
/// Control frames (Close/Ping/Pong) are emitted immediately and never touch
/// this state (they are always FIN=1 per RFC 6455 §5.5).
struct WsMessageAssembler {
    /// `Some(opcode)` when a fragmented message is in progress (opcode of the
    /// START frame); `None` when idle.
    start_opcode: Option<WsOpcode>,
    buffer: Vec<u8>,
    /// Set once fragments stopped being appended because the reassembled size
    /// hit [`MAX_REASSEMBLED_MESSAGE_BYTES`]. Propagated to the final emitted
    /// message so the UI can flag the capture as partial instead of silently
    /// presenting a prefix as if it were the whole message (P2 4.1-7).
    truncated: bool,
}

impl WsMessageAssembler {
    const fn new() -> Self {
        Self {
            start_opcode: None,
            buffer: Vec::new(),
            truncated: false,
        }
    }

    /// Reset to idle (used on protocol violations / mid-message stream end).
    fn reset(&mut self) {
        self.start_opcode = None;
        self.buffer.clear();
        self.truncated = false;
    }
}

// ---------------------------------------------------------------------------
// Frame parsing (cancellation-safe: buffer-fed)
//
// The relay polls both directions' frame reads inside one `tokio::select!`.
// When any other arm wins (an injected frame, the close-grace deadline, the
// peer direction ending), the in-progress parse future is DROPPED — and with
// it any bytes a naive `read_exact`-based parser had already consumed from
// the stream. Losing those bytes desynchronizes the stream permanently (the
// next "header" starts mid-payload). The parse is therefore split into a
// PURE synchronous step over a caller-owned buffer plus an append-only read
// loop: bytes enter the buffer only via completed `read()` calls, so a
// cancelled attempt leaves everything it saw in the buffer for the next one.
// ---------------------------------------------------------------------------

/// How many bytes a single `read()` call may pull into the frame buffer.
const WS_FRAME_READ_CHUNK_BYTES: usize = 8 * 1024;

/// Try to parse one complete WebSocket frame from the front of `buf`.
///
/// Returns `Ok(None)` when `buf` holds an incomplete frame (more bytes are
/// needed), `Ok(Some((frame, consumed)))` with the UNMASKED frame and the
/// number of bytes it occupied, or a protocol-violation error (close code
/// 1002 territory: RSV bits, reserved opcodes, fragmented/oversized control
/// frames, declared length over the frame-size limit).
fn try_parse_ws_frame(buf: &[u8]) -> Result<Option<(WsFrame, usize)>, ProxyError> {
    if buf.len() < 2 {
        return Ok(None);
    }
    let head = [buf[0], buf[1]];

    let fin = (head[0] & 0x80) != 0;
    // RFC 6455 §5.2: RSV1/RSV2/RSV3 MUST be zero unless an extension
    // negotiated during the opening handshake gives meaning. AIProxy does not
    // negotiate WS extensions, so any set RSV bit is a protocol violation
    // (close code 1002).
    let rsv_bits = head[0] & 0x70;
    if rsv_bits != 0 {
        return Err(ws_protocol_error(format!(
            "RSV bit(s) set (0x{rsv_bits:02x}) without negotiated extension"
        )));
    }
    let opcode_raw = head[0] & 0x0F;
    // RFC 6455 §5.2: opcodes 3-7 and 11-15 are reserved and MUST fail the
    // connection (close code 1002). The previous `from_u8` silently mapped
    // them to Binary, letting malformed/reserved frames pass through the relay.
    if (3..=7).contains(&opcode_raw) || (11..=15).contains(&opcode_raw) {
        return Err(ws_protocol_error(format!(
            "frame uses reserved opcode {opcode_raw}"
        )));
    }
    let opcode = WsOpcode::from_u8(opcode_raw);
    let mask = (head[1] & 0x80) != 0;
    let mut payload_len = (head[1] & 0x7F) as u64;

    // RFC 6455 §5.5: control frames (close/ping/pong) MUST have FIN=1 and a
    // payload no longer than 125 bytes. A malicious/buggy peer sending a
    // fragmented or oversized control frame would otherwise corrupt relay state.
    if opcode.is_control() {
        if !fin {
            return Err(ws_protocol_error(
                "control frame must not be fragmented (FIN=1 required)",
            ));
        }
        if payload_len > 125 {
            return Err(ws_protocol_error(format!(
                "control frame payload length {payload_len} exceeds 125-byte limit"
            )));
        }
    }

    let mut offset = 2usize;
    if payload_len == 126 {
        if buf.len() < offset + 2 {
            return Ok(None);
        }
        payload_len = u16::from_be_bytes([buf[offset], buf[offset + 1]]) as u64;
        offset += 2;
    } else if payload_len == 127 {
        if buf.len() < offset + 8 {
            return Ok(None);
        }
        let ext: [u8; 8] = buf[offset..offset + 8].try_into().expect("8 bytes");
        payload_len = u64::from_be_bytes(ext);
        offset += 8;
    }

    if payload_len > MAX_WS_FRAME_SIZE {
        return Err(ws_protocol_error(format!(
            "payload length {payload_len} exceeds limit {MAX_WS_FRAME_SIZE}"
        )));
    }

    let mut mask_key = [0u8; 4];
    if mask {
        if buf.len() < offset + 4 {
            return Ok(None);
        }
        mask_key.copy_from_slice(&buf[offset..offset + 4]);
        offset += 4;
    }

    let payload_len = usize::try_from(payload_len)
        .map_err(|_| ws_protocol_error("payload length does not fit in usize"))?;
    if buf.len() < offset + payload_len {
        return Ok(None);
    }
    let mut payload = buf[offset..offset + payload_len].to_vec();
    if mask {
        for (i, byte) in payload.iter_mut().enumerate() {
            *byte ^= mask_key[i % 4];
        }
    }

    Ok(Some((
        WsFrame {
            fin,
            opcode,
            mask: false, // payload is now unmasked
            payload,
        },
        offset + payload_len,
    )))
}

/// Read one WebSocket frame from `reader`, staging bytes through `buf`.
///
/// The buffer is owned by the CALLER and persists across cancellations of
/// this future (the relay's `select!` drops this future whenever another arm
/// wins), so partially received frames are never lost — see the module
/// comment above.
///
/// P1-1 timeout semantics, preserved from the previous `read_exact`-based
/// parser: while the buffer is EMPTY we are between frames — heartbeat gaps
/// and quiet push connections are normal, so the wait is bounded by
/// `crate::timeout_for(crate::TimeoutKind::WsFrameIdle)` (minutes-level). Once any byte of the frame is
/// staged the frame is in flight and every further wait is bounded by
/// `crate::timeout_for(crate::TimeoutKind::WsFrameRead)` so a stalled peer cannot drag a half-delivered
/// frame forever.
pub async fn read_ws_frame<R: AsyncReadExt + Unpin>(
    reader: &mut R,
    buf: &mut Vec<u8>,
) -> Result<WsFrame, ProxyError> {
    let read_timeout = crate::timeout_for(crate::TimeoutKind::WsFrameRead);
    let idle_timeout = crate::timeout_for(crate::TimeoutKind::WsFrameIdle);

    loop {
        if let Some((frame, used)) = try_parse_ws_frame(buf)? {
            buf.drain(..used);
            return Ok(frame);
        }

        let ceiling = if buf.is_empty() {
            idle_timeout
        } else {
            read_timeout
        };
        let mut chunk = [0u8; WS_FRAME_READ_CHUNK_BYTES];
        let bytes_read = timeout(ceiling, reader.read(&mut chunk))
            .await
            .map_err(|_| {
                if buf.is_empty() {
                    ProxyError::Other(format!(
                        "ws frame idle timed out ({}s between frames)",
                        idle_timeout.as_secs()
                    ))
                } else {
                    ProxyError::Other(format!("ws frame read timed out ({ceiling:?})"))
                }
            })?
            .map_err(ProxyError::IoError)?;
        if bytes_read == 0 {
            // EOF: surfaced as IoError(UnexpectedEof) so `is_clean_eof`
            // classifies it exactly as the previous parser did.
            return Err(ProxyError::IoError(std::io::Error::new(
                std::io::ErrorKind::UnexpectedEof,
                "ws stream ended",
            )));
        }
        buf.extend_from_slice(&chunk[..bytes_read]);
    }
}

/// Compatibility wrapper for the former public one-frame parser.
///
/// Retained for downstream source compatibility, but deprecated because a
/// throwaway buffer cannot preserve a second frame delivered in the same read.
/// New callers must use [`read_ws_frame`] with a persistent buffer.
#[cfg_attr(
    not(test),
    deprecated(note = "use read_ws_frame with a persistent buffer")
)]
pub async fn parse_ws_frame<R: AsyncReadExt + Unpin>(
    reader: &mut R,
) -> Result<WsFrame, ProxyError> {
    let mut buf = Vec::new();
    read_ws_frame(reader, &mut buf).await
}

// ---------------------------------------------------------------------------
// Frame writing (writing to async stream)
// ---------------------------------------------------------------------------

/// Write one WebSocket frame to an async stream.
/// Frames sent to the client are NOT masked (server-to-client).
/// Frames sent to the upstream server ARE masked (client-to-server simulation).
///
/// P0-2: this is called from inside the relay's `select!` branch bodies, so
/// every write and the final flush are bounded: the peer may accept no bytes
/// for at most the frame-idle window (`TimeoutKind::WsFrameIdle`), after which
/// the write fails with an I/O `TimedOut` error and the relay returns. Each
/// accepted (partial) write restarts the clock, so a slow peer that keeps
/// draining its socket is never mistaken for an idle/stalled one.
pub async fn write_ws_frame<W: AsyncWriteExt + Unpin>(
    writer: &mut W,
    frame: &WsFrame,
    mask_output: bool,
) -> Result<(), ProxyError> {
    let stall_timeout = crate::timeout_for(crate::TimeoutKind::WsFrameIdle);
    let mut head = [0u8; 2];

    if frame.fin {
        head[0] |= 0x80;
    }
    head[0] |= frame.opcode as u8;

    let payload_len = frame.payload.len();
    let mask_bit: u8 = if mask_output { 0x80 } else { 0 };

    if payload_len < 126 {
        head[1] = mask_bit | payload_len as u8;
        write_all_progress_bounded(writer, &head, stall_timeout).await?;
    } else if payload_len <= 65535 {
        head[1] = mask_bit | 126;
        let mut header = [0u8; 4];
        header[..2].copy_from_slice(&head);
        header[2..].copy_from_slice(&(payload_len as u16).to_be_bytes());
        write_all_progress_bounded(writer, &header, stall_timeout).await?;
    } else {
        head[1] = mask_bit | 127;
        let mut header = [0u8; 10];
        header[..2].copy_from_slice(&head);
        header[2..].copy_from_slice(&(payload_len as u64).to_be_bytes());
        write_all_progress_bounded(writer, &header, stall_timeout).await?;
    }

    if mask_output {
        let mask_key = rand::random::<[u8; 4]>();
        write_all_progress_bounded(writer, &mask_key, stall_timeout).await?;
        let mut offset = 0;
        let mut masked_chunk = vec![0u8; WS_MASK_CHUNK_BYTES.min(frame.payload.len().max(1))];
        while offset < frame.payload.len() {
            let end = (offset + masked_chunk.len()).min(frame.payload.len());
            let chunk = &frame.payload[offset..end];
            for (i, byte) in chunk.iter().enumerate() {
                masked_chunk[i] = *byte ^ mask_key[(offset + i) % 4];
            }
            write_all_progress_bounded(writer, &masked_chunk[..chunk.len()], stall_timeout).await?;
            offset = end;
        }
    } else {
        write_all_progress_bounded(writer, &frame.payload, stall_timeout).await?;
    }

    match timeout(stall_timeout, writer.flush()).await {
        Ok(Ok(())) => {}
        Ok(Err(error)) => return Err(ProxyError::IoError(error)),
        Err(_elapsed) => return Err(ws_write_stall_error("flush", stall_timeout)),
    }

    Ok(())
}

/// Build the I/O error reported when a peer accepts no bytes for the whole WS
/// write-stall window. `ErrorKind::TimedOut` lets the relay separate a stalled
/// write (must terminate immediately) from an ordinary broken/closed socket.
fn ws_write_stall_error(stage: &str, stall: Duration) -> ProxyError {
    ProxyError::IoError(std::io::Error::new(
        std::io::ErrorKind::TimedOut,
        format!(
            "ws {stage} stalled for {}ms with no accepted bytes",
            stall.as_millis()
        ),
    ))
}

/// Returns true when `err` is the write-stall timeout produced by
/// [`write_ws_frame`] / [`shutdown_ws_writer`].
fn is_ws_write_stall(err: &ProxyError) -> bool {
    matches!(
        err,
        ProxyError::IoError(io) if io.kind() == std::io::ErrorKind::TimedOut
    )
}

/// Write a whole byte slice while bounding how long the peer may accept NO
/// bytes. Every accepted (partial) write is progress and restarts the clock.
async fn write_all_progress_bounded<W: AsyncWriteExt + Unpin>(
    writer: &mut W,
    mut data: &[u8],
    stall_timeout: Duration,
) -> Result<(), ProxyError> {
    while !data.is_empty() {
        match timeout(stall_timeout, writer.write(data)).await {
            Ok(Ok(0)) => {
                return Err(ProxyError::IoError(std::io::Error::new(
                    std::io::ErrorKind::WriteZero,
                    "failed to write the whole ws frame",
                )));
            }
            Ok(Ok(count)) => data = &data[count..],
            Ok(Err(error)) => return Err(ProxyError::IoError(error)),
            Err(_elapsed) => return Err(ws_write_stall_error("frame write", stall_timeout)),
        }
    }
    Ok(())
}

/// Half-close a WS writer with the same no-progress window as frame writes.
///
/// Returns `Ok(())` for both a clean shutdown and a non-stall I/O error
/// (preserving the relay's previous best-effort shutdown behavior). `Err` is
/// only returned when the shutdown made no progress for the whole window; the
/// relay must then return instead of parking in a close/half-close path.
async fn shutdown_ws_writer<W: AsyncWriteExt + Unpin>(writer: &mut W) -> Result<(), ProxyError> {
    let stall_timeout = crate::timeout_for(crate::TimeoutKind::WsFrameIdle);
    match timeout(stall_timeout, writer.shutdown()).await {
        Ok(_result) => Ok(()),
        Err(_elapsed) => Err(ws_write_stall_error("shutdown", stall_timeout)),
    }
}

// ---------------------------------------------------------------------------
// Message data (emitted per-frame to the session layer)
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WsMessageData {
    pub id: String,
    pub session_id: String,
    pub direction: String,
    pub timestamp: String,
    pub opcode: String,
    pub payload_text: Option<String>,
    pub payload_size: usize,
    pub fin: bool,
    /// True when this capture is only a prefix of the original message because
    /// reassembly hit the size cap. `#[serde(default)]` keeps older persisted
    /// payloads (which predate the flag) deserializable as untruncated.
    #[serde(default)]
    pub truncated: bool,
}

/// Direction of a WebSocket message.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum WsDirection {
    ClientToServer,
    ServerToClient,
}

impl WsDirection {
    pub fn label(&self) -> &'static str {
        match self {
            WsDirection::ClientToServer => "clientToServer",
            WsDirection::ServerToClient => "serverToClient",
        }
    }
}

/// Build a WsMessageData from a parsed frame.
///
/// NOTE: this decodes the frame as a self-contained message. For a fragmented
/// message (Text/Binary start frame + Continuation frames) the relay uses
/// [`assemble_ws_message`] instead so that the text is decoded from the full
/// reassembled payload, not per-fragment (M1). This direct constructor remains
/// the right choice for control frames and for injected frames (which carry
/// their own start/FIN semantics).
pub fn build_ws_message(
    session_id: &str,
    direction: WsDirection,
    frame: &WsFrame,
) -> WsMessageData {
    build_ws_message_raw(
        session_id,
        direction,
        frame.opcode,
        &frame.payload,
        frame.fin,
    )
}

/// Build a `WsMessageData` from explicit opcode/payload/fin. Shared by the
/// per-frame constructor ([`build_ws_message`]) and the reassembled-message
/// path ([`assemble_ws_message`]).
fn build_ws_message_raw(
    session_id: &str,
    direction: WsDirection,
    opcode: WsOpcode,
    payload: &[u8],
    fin: bool,
) -> WsMessageData {
    let payload_text = if opcode == WsOpcode::Text {
        String::from_utf8(payload.to_vec()).ok()
    } else if opcode == WsOpcode::Close && !payload.is_empty() {
        // Close frame: first 2 bytes are status code, rest is reason
        if payload.len() > 2 {
            String::from_utf8(payload[2..].to_vec()).ok()
        } else {
            None
        }
    } else {
        None
    };

    WsMessageData {
        id: uuid::Uuid::new_v4().to_string(),
        session_id: session_id.to_string(),
        direction: direction.label().to_string(),
        timestamp: chrono::Utc::now().to_rfc3339(),
        opcode: opcode.label().to_string(),
        payload_text,
        payload_size: payload.len(),
        fin,
        // Single-frame captures are always complete; the reassembly path
        // overwrites this when the message hit the size cap.
        truncated: false,
    }
}

/// Hand one captured WS message to the byte-budgeted capture channel.
///
/// The capture pipeline is a side channel: a stalled consumer (full bounded
/// channel, stopped UI collector) must never freeze frame forwarding, which
/// used to hold the whole relay select loop — and its connection permit —
/// indefinitely (review M-12).
///
/// P0-3: admission goes through [`crate::capture_budget::send_capture`] in
/// [`crate::capture_budget::CaptureSendMode::Ws`]. Byte-budget exhaustion (or
/// an oversized message) drops the capture immediately without waiting;
/// when budget is available but the bounded channel is full, the existing
/// [`crate::TimeoutKind::WsCaptureSend`] wait still applies. Budget-less
/// callers keep that same timeout, so the legacy relay behavior is unchanged.
async fn send_capture_message(
    ws_sender: &mpsc::Sender<WsMessageData>,
    capture_budget: Option<&crate::capture_budget::CaptureBudget>,
    msg: WsMessageData,
) {
    let cost = crate::capture_budget::capture_cost_ws_message(&msg);
    let result = crate::capture_budget::send_capture(
        ws_sender,
        capture_budget,
        msg,
        cost,
        crate::capture_budget::CaptureSendMode::Ws,
    )
    .await;
    crate::capture_budget::log_capture_send_result("ws_capture_send_dropped", result);
}

/// Feed one data frame into the assembler and return the reassembled message to
/// emit, if any.
///
/// - A START frame (Text/Binary) with FIN=1 → emit immediately (single-frame
///   message; the common case).
/// - A START frame with FIN=0 → begin buffering; emit nothing.
/// - A Continuation frame with FIN=0 → append; emit nothing.
/// - A Continuation frame with FIN=1 → append and emit the whole message using
///   the START frame's opcode (so a fragmented Text message decodes as Text).
///
/// Protocol violations (a Continuation with no message in progress, a START
/// frame while a message is in progress, or exceeding the reassembly cap) reset
/// the assembler and emit a best-effort single-frame message for the offending
/// frame so the capture is not silently dropped.
fn assemble_ws_message(
    session_id: &str,
    direction: WsDirection,
    frame: &WsFrame,
    assembler: &mut WsMessageAssembler,
) -> WsMessageData {
    // Control frames are never fragmented: emit one-frame-per-message and do
    // not touch the in-progress reassembly (RFC 6455 §5.4 allows control frames
    // to be interleaved between data fragments).
    if frame.opcode.is_control() {
        return build_ws_message(session_id, direction, frame);
    }

    match frame.opcode {
        WsOpcode::Text | WsOpcode::Binary => {
            if assembler.start_opcode.is_some() {
                // A new START frame arrived mid-message: protocol violation.
                // Reset and emit this frame standalone.
                tracing::warn!(
                    event = "ws_fragment_unexpected_start",
                    session_id = %session_id,
                    "ws_fragment_unexpected_start"
                );
                assembler.reset();
                return build_ws_message(session_id, direction, frame);
            }
            if frame.fin {
                // Unfragmented message: emit directly, no buffering needed.
                return build_ws_message(session_id, direction, frame);
            }
            // Fragmented start: begin buffering.
            assembler.start_opcode = Some(frame.opcode);
            assembler.buffer.clear();
            if frame.payload.len() <= MAX_REASSEMBLED_MESSAGE_BYTES {
                assembler.buffer.extend_from_slice(&frame.payload);
            } else {
                // The message is over the cap before its first continuation
                // even arrives; keep buffering disabled and remember to flag
                // the final capture as truncated (P2 4.1-7).
                assembler.truncated = true;
            }
            // Emit an intermediate capture so the UI shows the fragment with
            // FIN=false; the final reassembled message is emitted on FIN.
            build_ws_message(session_id, direction, frame)
        }
        WsOpcode::Continuation => {
            let Some(start_opcode) = assembler.start_opcode else {
                // Continuation without a start frame: protocol violation.
                tracing::warn!(
                    event = "ws_fragment_continuation_without_start",
                    session_id = %session_id,
                    "ws_fragment_continuation_without_start"
                );
                return build_ws_message(session_id, direction, frame);
            };
            if assembler.truncated {
                // Already over the cap: drop every further fragment so the
                // retained buffer remains an exact prefix of the original
                // message rather than a patchwork of kept/dropped chunks.
            } else if assembler.buffer.len() + frame.payload.len() <= MAX_REASSEMBLED_MESSAGE_BYTES
            {
                assembler.buffer.extend_from_slice(&frame.payload);
            } else {
                // Over the cap: stop appending and flag the final capture.
                assembler.truncated = true;
                tracing::warn!(
                    event = "ws_message_truncated",
                    session_id = %session_id,
                    cap_bytes = MAX_REASSEMBLED_MESSAGE_BYTES,
                    "reassembled ws message exceeded capture cap; capture is truncated"
                );
            }
            if frame.fin {
                // Final fragment: emit the whole reassembled message under the
                // START frame's opcode so multi-byte UTF-8 decodes correctly.
                let mut message = build_ws_message_raw(
                    session_id,
                    direction,
                    start_opcode,
                    &assembler.buffer,
                    true,
                );
                message.truncated = assembler.truncated;
                assembler.reset();
                message
            } else {
                // Intermediate continuation: emit the fragment with FIN=false.
                build_ws_message(session_id, direction, frame)
            }
        }
        // Control frames were handled above; this is unreachable.
        _ => build_ws_message(session_id, direction, frame),
    }
}

/// Reconstruct raw frame bytes from a WsFrame for forwarding.
///
/// `mask_output` follows RFC 6455 §5.3: the proxy acts as the *server* to the
/// client (never masks server→client frames) and as the *client* to the
/// upstream (must mask every client→server frame). Callers forwarding toward
/// the upstream pass `true`; callers forwarding toward the client pass `false`.
pub async fn forward_raw_frame<W: AsyncWriteExt + Unpin>(
    writer: &mut W,
    frame: &WsFrame,
    mask_output: bool,
) -> Result<(), ProxyError> {
    write_ws_frame(writer, frame, mask_output).await
}

// ---------------------------------------------------------------------------
// Injection support (replay into active connections)
// ---------------------------------------------------------------------------

/// Request to inject a frame into an active WS connection.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WsInjectRequest {
    pub direction: WsDirection,
    pub opcode: WsOpcode,
    pub payload: String,
    pub fin: bool,
}

/// Connection status for a WS session.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum WsConnectionStatus {
    Active,
    Closed,
}

struct WsConnectionEntry {
    inject_sender: mpsc::Sender<WsInjectRequest>,
    status: WsConnectionStatus,
}

/// Capacity of the per-session WS inject channel (M5). Bounded so a fast or
/// misbehaving injector cannot drive the relay task's memory without
/// backpressure. 64 frames is ample headroom for interactive replay; an inject
/// that would overflow returns a clear error to the caller instead of queuing
/// indefinitely.
pub(crate) const WS_INJECT_CHANNEL_CAPACITY: usize = 64;

/// Global registry of active WS connections, keyed by session_id.
pub struct WsConnectionRegistry {
    connections: Mutex<HashMap<String, WsConnectionEntry>>,
}

impl Default for WsConnectionRegistry {
    fn default() -> Self {
        Self::new()
    }
}

impl WsConnectionRegistry {
    pub fn new() -> Self {
        Self {
            connections: Mutex::new(HashMap::new()),
        }
    }

    pub fn register(&self, session_id: String, sender: mpsc::Sender<WsInjectRequest>) {
        let mut map = self.connections.lock().unwrap_or_else(|e| e.into_inner());
        if map.contains_key(&session_id) {
            tracing::warn!(
                event = "ws_registry_duplicate_session",
                session_id = %session_id,
                "ws_registry_duplicate_session"
            );
        }
        map.insert(
            session_id,
            WsConnectionEntry {
                inject_sender: sender,
                status: WsConnectionStatus::Active,
            },
        );
    }

    pub fn mark_closed(&self, session_id: &str) {
        let mut map = self.connections.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(entry) = map.get_mut(session_id) {
            entry.status = WsConnectionStatus::Closed;
        }
    }

    pub fn unregister(&self, session_id: &str) {
        let mut map = self.connections.lock().unwrap_or_else(|e| e.into_inner());
        map.remove(session_id);
    }

    pub fn get_status(&self, session_id: &str) -> WsConnectionStatus {
        let map = self.connections.lock().unwrap_or_else(|e| e.into_inner());
        map.get(session_id)
            .map(|e| e.status)
            .unwrap_or(WsConnectionStatus::Closed)
    }

    pub fn inject(&self, session_id: &str, request: WsInjectRequest) -> Result<(), ProxyError> {
        let map = self.connections.lock().unwrap_or_else(|e| e.into_inner());
        let entry = map.get(session_id).ok_or_else(|| {
            ProxyError::Other(format!(
                "WebSocket session {} is not active or does not exist",
                session_id
            ))
        })?;
        if entry.status != WsConnectionStatus::Active {
            return Err(ProxyError::Other(format!(
                "WebSocket session {} is closed",
                session_id
            )));
        }
        // M5: `try_send` is non-blocking and returns a clear error when the
        // bounded inject channel is full, instead of growing it without bound.
        // A full queue means the relay is draining slower than injects arrive;
        // surface that to the caller rather than buffering unbounded memory.
        entry
            .inject_sender
            .try_send(request)
            .map_err(|e| ProxyError::Other(format!("Failed to inject frame: {e}")))
    }
}

static WS_REGISTRY: OnceLock<WsConnectionRegistry> = OnceLock::new();

pub fn global_ws_registry() -> &'static WsConnectionRegistry {
    WS_REGISTRY.get_or_init(WsConnectionRegistry::new)
}

/// Payload pushed to the frontend when a WS connection's status flips.
/// Contract: docs/API_SPEC.md §7.3 `ws-connection-status` and
/// `packages/shared-types` `WsConnectionStatusEvent`
/// (`{ sessionId: string; status: "active" | "closed" }`).
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct WsConnectionStatusPayload {
    pub session_id: String,
    pub status: WsConnectionStatus,
}

/// Emit a `ws-connection-status` event through the shared event-emitter
/// callback (the same framework-agnostic channel breakpoint events use).
/// Called where the registry state flips: `active` when the relay starts and
/// `closed` when the relay ends or the upgrade handoff fails, so the UI never
/// shows a stale "active" indicator for a dead connection.
pub(crate) fn emit_ws_connection_status(
    emitter: &Option<crate::BreakpointEventEmitter>,
    session_id: &str,
    status: WsConnectionStatus,
) {
    let Some(ref emit) = emitter else {
        return;
    };
    let payload = serde_json::to_value(WsConnectionStatusPayload {
        session_id: session_id.to_string(),
        status,
    })
    .unwrap_or_else(|e| {
        tracing::error!(
            event = "ws_connection_status_serialize_failed",
            error = %e,
            "ws_connection_status_serialize_failed"
        );
        serde_json::Value::Null
    });
    emit("ws-connection-status", payload);
}

// ---------------------------------------------------------------------------
// Frame relay with injection support
// ---------------------------------------------------------------------------

/// Build a Close control frame carrying the given RFC 6455 status code.
/// Used to answer a protocol violation (e.g. code 1002) before dropping a peer.
fn close_frame(code: u16) -> WsFrame {
    WsFrame {
        fin: true,
        opcode: WsOpcode::Close,
        mask: false,
        payload: code.to_be_bytes().to_vec(),
    }
}

/// Relay WebSocket frames between client and upstream until the connection closes.
/// Emits each parsed frame as a WsMessageData via the sender.
/// Accepts an injection receiver for replaying frames into the connection.
///
/// Error handling per RFC 6455:
/// - A clean stream EOF from a peer is a normal close (relay just ends).
/// - A genuine protocol violation (reserved opcode, fragmented/oversized
///   control frame, oversized payload, RSV bit set without an extension) is
///   answered with a Close frame carrying status code 1002 before the relay
///   ends, instead of being silently dropped.
/// - Read timeouts are NOT treated as protocol errors (the peer may simply be
///   slow); the relay just ends.
///
/// Close handling (H9):
/// - When either side sends a Close frame, the relay forwards it, shuts down
///   the peer's writer (so a compliant peer sees the close and echoes one
///   back), and arms a close-grace deadline (`crate::timeout_for(crate::TimeoutKind::WsCloseGrace)`).
/// - If the peer never echoes a Close (non-compliant server, packet loss,
///   half-closed connection) the grace deadline fires and the relay force-
///   terminates, preventing an unbounded `parse_ws_frame` wait and TCP leak.
/// - The grace deadline is also armed on a stream end (EOF/protocol error/
///   timeout) so a peer that stays silent after one side ends cannot pin the
///   relay either. The normal both-sides-close path still exits immediately
///   when both sides are done.
///
/// Bounded writes (P0-2): every write performed inside a `select!` branch body
/// — data frames, forwarded Close frames, synthesized Close(1002) answers,
/// half-close `shutdown()` calls, and injected frames — is progress-aware and
/// bounded by `TimeoutKind::WsFrameIdle`. A peer that accepts no bytes for the
/// whole window makes the write fail and the relay return (releasing the
/// caller's connection slot); each accepted partial write restarts the clock so
/// a slow peer that keeps draining data is not treated as idle.
///
/// This compatibility entry point keeps the original signature and runs with
/// no capture byte budget. Production callers use
/// [`relay_websocket_frames_with_budget`] so captured frames are admitted
/// through the server's capture byte budget.
pub async fn relay_websocket_frames<C, U>(
    client_stream: &mut C,
    upstream_stream: &mut U,
    session_id: &str,
    ws_sender: &mpsc::Sender<WsMessageData>,
    inject_rx: &mut mpsc::Receiver<WsInjectRequest>,
) where
    C: AsyncReadExt + AsyncWriteExt + Unpin,
    U: AsyncReadExt + AsyncWriteExt + Unpin,
{
    relay_websocket_frames_with_budget(
        client_stream,
        upstream_stream,
        session_id,
        ws_sender,
        None,
        inject_rx,
    )
    .await;
}

/// Production relay entry point with capture byte-budget admission.
///
/// Same relay semantics as [`relay_websocket_frames`], but each captured
/// message is admitted through `capture_budget` with
/// [`crate::capture_budget::CaptureSendMode::Ws`]:
/// - byte-budget exhaustion (or an oversized message) drops that capture
///   immediately without waiting, while frame forwarding continues;
/// - when budget is available but the capture channel is full, the existing
///   bounded `TimeoutKind::WsCaptureSend` wait still applies;
/// - `None` preserves the legacy budget-less behavior.
pub(crate) async fn relay_websocket_frames_with_budget<C, U>(
    client_stream: &mut C,
    upstream_stream: &mut U,
    session_id: &str,
    ws_sender: &mpsc::Sender<WsMessageData>,
    capture_budget: Option<&crate::capture_budget::CaptureBudget>,
    inject_rx: &mut mpsc::Receiver<WsInjectRequest>,
) where
    C: AsyncReadExt + AsyncWriteExt + Unpin,
    U: AsyncReadExt + AsyncWriteExt + Unpin,
{
    let mut client_done = false;
    let mut upstream_done = false;
    // Per-direction message reassembly (M1): accumulate fragmented Text/Binary
    // messages so the final FIN frame decodes the whole payload as one message
    // instead of decoding each Continuation fragment in isolation.
    let mut client_assembler = WsMessageAssembler::new();
    let mut upstream_assembler = WsMessageAssembler::new();
    // Partially received frames, staged per direction. Owned by the relay
    // loop (NOT by the select! arm futures) so a cancelled parse attempt —
    // any other arm winning — keeps every byte it already read. Without this
    // a frame header consumed right before an injection/grace/peer event
    // would be lost and the stream would desync permanently.
    let mut client_read_buf: Vec<u8> = Vec::new();
    let mut upstream_read_buf: Vec<u8> = Vec::new();
    // Once the injection channel is closed it will keep returning `None`, which
    // would busy-spin the select! loop. Track it so we stop polling it.
    let mut inject_closed = false;
    // H9: once a Close frame has been seen from either side, arm a grace
    // deadline. A compliant peer echoes a Close back and the loop exits via
    // the normal both-done path. A non-compliant / half-closed / packet-losing
    // peer that never closebacks would otherwise leave the relay blocked on
    // `parse_ws_frame` forever (TCP leak). When the grace elapses we force the
    // loop to terminate.
    let close_grace = crate::timeout_for(crate::TimeoutKind::WsCloseGrace);
    let mut close_grace_deadline: Option<tokio::time::Instant> = None;

    loop {
        if client_done && upstream_done {
            break;
        }

        // Snapshot the grace deadline for this iteration so the select! branch
        // can poll it (or stay pending if no Close has been seen yet).
        let grace_wait = async {
            match close_grace_deadline {
                Some(deadline) => {
                    let now = tokio::time::Instant::now();
                    if now >= deadline {
                        return;
                    }
                    tokio::time::sleep_until(deadline).await;
                }
                None => {
                    // No Close seen yet: never fire.
                    std::future::pending::<()>().await;
                }
            }
        };

        tokio::select! {
            // H9: close-grace expired — force-terminate even if the peer never
            // closebacks. Log at debug (not warn) because this is the expected
            // recovery path for non-compliant peers.
            _ = grace_wait => {
                tracing::debug!(
                    event = "ws_relay_close_grace_expired",
                    session_id = %session_id,
                    grace_ms = close_grace.as_millis() as u64,
                    client_done,
                    upstream_done,
                    "ws_relay_close_grace_expired"
                );
                break;
            }
            client_result = async {
                if client_done {
                    std::future::pending::<Option<Result<WsFrame, ProxyError>>>().await;
                    return None;
                }
                Some(read_ws_frame(client_stream, &mut client_read_buf).await)
            } => {
                match client_result {
                    Some(Ok(frame)) => {
                        let msg = assemble_ws_message(
                            session_id,
                            WsDirection::ClientToServer,
                            &frame,
                            &mut client_assembler,
                        );
                        send_capture_message(ws_sender, capture_budget, msg).await;

                        if frame.opcode == WsOpcode::Close {
                            // Legitimate Close from the client: forward masked
                            // per RFC 6455 §5.3 (proxy acts as client to
                            // upstream, so every client→server frame — including
                            // Close — must be masked). H1: the previous call used
                            // forward_raw_frame which hard-coded mask_output=false,
                            // making Close the only unmasked client→upstream frame
                            // and causing strict upstreams to fail the handshake
                            // with Close(1002).
                            if let Err(e) =
                                forward_raw_frame(upstream_stream, &frame, true).await
                            {
                                if is_ws_write_stall(&e) {
                                    tracing::debug!(
                                        event = "ws_relay_client_close_write_stalled",
                                        session_id = %session_id,
                                        error = %e,
                                        "ws_relay_client_close_write_stalled"
                                    );
                                    break;
                                }
                                tracing::debug!(
                                    event = "ws_relay_client_to_upstream_close_write_failed",
                                    error = %e,
                                    "ws_relay_client_to_upstream_close_write_failed"
                                );
                            }
                            client_done = true;
                            // H9: shutdown the upstream write side so a compliant
                            // upstream sees its peer close and echoes a Close
                            // back. Arm the grace deadline to bound the wait for
                            // non-compliant upstreams.
                            if let Err(e) = shutdown_ws_writer(upstream_stream).await {
                                tracing::debug!(
                                    event = "ws_relay_upstream_shutdown_stalled",
                                    session_id = %session_id,
                                    error = %e,
                                    "ws_relay_upstream_shutdown_stalled"
                                );
                                break;
                            }
                            if close_grace_deadline.is_none() {
                                close_grace_deadline =
                                    Some(tokio::time::Instant::now() + close_grace);
                            }
                        } else {
                            // Forward to upstream masked per RFC 6455 §5.1 (proxy acts as client to upstream)
                            if let Err(e) = write_ws_frame(upstream_stream, &frame, true).await {
                                tracing::debug!(event = "ws_relay_client_to_upstream_write_failed", error = %e, "ws_relay_client_to_upstream_write_failed");
                                break;
                            }
                        }
                    }
                    Some(Err(e)) => {
                        // H10: distinguish clean EOF from protocol violations.
                        // Clean EOF → normal end. Protocol error → answer Close(1002)
                        // to the violating peer (client). Timeouts/other errors → end.
                        if is_ws_protocol_error(&e) {
                            tracing::debug!(
                                event = "ws_relay_client_protocol_error",
                                session_id = %session_id,
                                error = %e,
                                "answering Close(1002) to client for protocol violation"
                            );
                            if let Err(e) =
                                write_ws_frame(client_stream, &close_frame(1002), false).await
                            {
                                if is_ws_write_stall(&e) {
                                    tracing::debug!(
                                        event = "ws_relay_client_close_answer_stalled",
                                        session_id = %session_id,
                                        error = %e,
                                        "ws_relay_client_close_answer_stalled"
                                    );
                                    break;
                                }
                                tracing::debug!(
                                    event = "ws_relay_client_close_answer_failed",
                                    error = %e,
                                    "ws_relay_client_close_answer_failed"
                                );
                            }
                        }
                        client_done = true;
                        // A stream ending (EOF/protocol error/timeout) is itself a
                        // terminal signal from this side; arm the grace so a peer
                        // that never closes cannot pin the relay.
                        if close_grace_deadline.is_none() {
                            close_grace_deadline =
                                Some(tokio::time::Instant::now() + close_grace);
                        }
                    }
                    None => {}
                }
            }
            upstream_result = async {
                if upstream_done {
                    std::future::pending::<Option<Result<WsFrame, ProxyError>>>().await;
                    return None;
                }
                Some(read_ws_frame(upstream_stream, &mut upstream_read_buf).await)
            } => {
                match upstream_result {
                    Some(Ok(frame)) => {
                        let msg = assemble_ws_message(
                            session_id,
                            WsDirection::ServerToClient,
                            &frame,
                            &mut upstream_assembler,
                        );
                        send_capture_message(ws_sender, capture_budget, msg).await;

                        if frame.opcode == WsOpcode::Close {
                            // Legitimate Close from the upstream: forward to the
                            // client unmasked (server→client frames are never
                            // masked per RFC 6455 §5.3).
                            if let Err(e) =
                                forward_raw_frame(client_stream, &frame, false).await
                            {
                                if is_ws_write_stall(&e) {
                                    tracing::debug!(
                                        event = "ws_relay_upstream_close_write_stalled",
                                        session_id = %session_id,
                                        error = %e,
                                        "ws_relay_upstream_close_write_stalled"
                                    );
                                    break;
                                }
                                tracing::debug!(
                                    event = "ws_relay_upstream_to_client_close_write_failed",
                                    error = %e,
                                    "ws_relay_upstream_to_client_close_write_failed"
                                );
                            }
                            upstream_done = true;
                            // H9: shutdown the client write side so a compliant
                            // client echoes a Close back. Arm the grace deadline
                            // to bound the wait for non-compliant clients.
                            if let Err(e) = shutdown_ws_writer(client_stream).await {
                                tracing::debug!(
                                    event = "ws_relay_client_shutdown_stalled",
                                    session_id = %session_id,
                                    error = %e,
                                    "ws_relay_client_shutdown_stalled"
                                );
                                break;
                            }
                            if close_grace_deadline.is_none() {
                                close_grace_deadline =
                                    Some(tokio::time::Instant::now() + close_grace);
                            }
                        } else {
                            if let Err(e) = forward_raw_frame(client_stream, &frame, false).await {
                                tracing::debug!(event = "ws_relay_upstream_to_client_write_failed", error = %e, "ws_relay_upstream_to_client_write_failed");
                                break;
                            }
                        }
                    }
                    Some(Err(e)) => {
                        // H10: distinguish clean EOF from protocol violations.
                        // Protocol error from upstream → answer Close(1002) to
                        // upstream (masked, since the proxy acts as its client).
                        // Timeouts/other errors → end.
                        if is_ws_protocol_error(&e) {
                            tracing::debug!(
                                event = "ws_relay_upstream_protocol_error",
                                session_id = %session_id,
                                error = %e,
                                "answering Close(1002) to upstream for protocol violation"
                            );
                            if let Err(e) =
                                write_ws_frame(upstream_stream, &close_frame(1002), true).await
                            {
                                if is_ws_write_stall(&e) {
                                    tracing::debug!(
                                        event = "ws_relay_upstream_close_answer_stalled",
                                        session_id = %session_id,
                                        error = %e,
                                        "ws_relay_upstream_close_answer_stalled"
                                    );
                                    break;
                                }
                                tracing::debug!(
                                    event = "ws_relay_upstream_close_answer_failed",
                                    error = %e,
                                    "ws_relay_upstream_close_answer_failed"
                                );
                            }
                        }
                        upstream_done = true;
                        if close_grace_deadline.is_none() {
                            close_grace_deadline =
                                Some(tokio::time::Instant::now() + close_grace);
                        }
                    }
                    None => {}
                }
            }
            inject_result = async {
                if inject_closed {
                    std::future::pending::<Option<WsInjectRequest>>().await;
                    return None;
                }
                inject_rx.recv().await
            }, if !inject_closed => {
                match inject_result {
                    Some(req) => {
                        let frame = WsFrame {
                            fin: req.fin,
                            opcode: req.opcode,
                            mask: false,
                            payload: req.payload.into_bytes(),
                        };
                        let write_result = match req.direction {
                            WsDirection::ClientToServer => {
                                write_ws_frame(upstream_stream, &frame, true).await
                            }
                            WsDirection::ServerToClient => {
                                write_ws_frame(client_stream, &frame, false).await
                            }
                        };
                        if let Err(e) = write_result {
                            tracing::debug!(event = "ws_inject_write_failed", error = %e, "ws_inject_write_failed");
                            break;
                        }
                        let msg = build_ws_message(session_id, req.direction, &frame);
                        send_capture_message(ws_sender, capture_budget, msg).await;
                    }
                    None => {
                        // Injection channel closed; stop listening for injects
                        // so the closed receiver does not busy-spin the loop.
                        inject_closed = true;
                    }
                }
            }
        }
    }

    tracing::debug!(
        event = "ws_relay_ended",
        session_id = %session_id,
        "ws_relay_ended"
    );
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::pin::Pin;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::Arc;
    use std::task::{Context, Poll};
    use tokio::io::{AsyncRead, AsyncWrite, ReadBuf};
    use tokio::time::sleep;

    #[test]
    fn opcode_round_trip() {
        assert_eq!(WsOpcode::from_u8(1), WsOpcode::Text);
        assert_eq!(WsOpcode::from_u8(2), WsOpcode::Binary);
        assert_eq!(WsOpcode::from_u8(8), WsOpcode::Close);
        assert_eq!(WsOpcode::from_u8(9), WsOpcode::Ping);
        assert_eq!(WsOpcode::from_u8(10), WsOpcode::Pong);
    }

    // M-12 guard: a stalled capture consumer (full bounded channel) must
    // never freeze the relay — the bounded send drops the frame after the
    // WsCaptureSend deadline instead of parking forever.
    #[tokio::test]
    async fn send_capture_message_drops_the_frame_when_the_channel_is_stalled() {
        let _ws_lock = crate::WS_TIMEOUT_TEST_LOCK.lock().await;
        let (sender, receiver) = tokio::sync::mpsc::channel::<WsMessageData>(1);
        // Occupy the single slot so the next send would park.
        let filler = build_ws_message(
            "filler",
            WsDirection::ClientToServer,
            &WsFrame {
                fin: true,
                opcode: WsOpcode::Text,
                mask: false,
                payload: b"first".to_vec(),
            },
        );
        sender
            .send(filler)
            .await
            .expect("channel has capacity for the filler");

        let _guard = crate::override_timeout_for_test(
            crate::TimeoutKind::WsCaptureSend,
            Duration::from_millis(100),
        );

        let stalled = build_ws_message(
            "sess-1",
            WsDirection::ClientToServer,
            &WsFrame {
                fin: true,
                opcode: WsOpcode::Text,
                mask: false,
                payload: b"second".to_vec(),
            },
        );
        // Must return (not hang) and drop the stalled frame.
        send_capture_message(&sender, None, stalled).await;
        assert_eq!(
            receiver.len(),
            1,
            "the stalled frame must be dropped, not queued"
        );
    }

    // P0-3: with a capture byte budget, a full channel still keeps the
    // bounded WsCaptureSend wait (budget was available), and a timed-out send
    // must release the bytes it reserved before waiting.
    #[tokio::test]
    async fn send_capture_message_with_budget_bounds_full_queue_and_releases_bytes() {
        let _ws_lock = crate::WS_TIMEOUT_TEST_LOCK.lock().await;
        const LIMIT: usize = 1_000_000;
        let _guard = crate::override_timeout_for_test(
            crate::TimeoutKind::WsCaptureSend,
            Duration::from_millis(100),
        );
        let budget = crate::capture_budget::CaptureBudget::new(LIMIT);
        let (sender, mut receiver) = mpsc::channel::<WsMessageData>(1);
        let filler = build_ws_message(
            "filler",
            WsDirection::ClientToServer,
            &WsFrame {
                fin: true,
                opcode: WsOpcode::Text,
                mask: false,
                payload: b"first".to_vec(),
            },
        );
        sender
            .send(filler)
            .await
            .expect("channel has capacity for the filler");

        let stalled = build_ws_message(
            "sess-budget-full",
            WsDirection::ClientToServer,
            &WsFrame {
                fin: true,
                opcode: WsOpcode::Text,
                mask: false,
                payload: b"second".to_vec(),
            },
        );
        let started = std::time::Instant::now();
        send_capture_message(&sender, Some(&budget), stalled).await;
        let elapsed = started.elapsed();

        assert!(
            elapsed >= Duration::from_millis(80) && elapsed < Duration::from_secs(1),
            "budget-available queue-full send must keep the bounded WsCaptureSend wait, took {elapsed:?}"
        );
        assert_eq!(
            receiver.len(),
            1,
            "the stalled frame must be dropped, not queued"
        );
        assert_eq!(
            budget.available_bytes(),
            LIMIT,
            "a timed-out budgeted send must release its reserved bytes"
        );
        let _ = receiver.recv().await;
    }

    // M-12 guard: a disconnected capture consumer resolves immediately
    // instead of hanging the relay.
    #[tokio::test]
    async fn send_capture_message_returns_promptly_when_the_receiver_is_gone() {
        let (sender, receiver) = tokio::sync::mpsc::channel::<WsMessageData>(1);
        drop(receiver);

        let message = build_ws_message(
            "sess-1",
            WsDirection::ServerToClient,
            &WsFrame {
                fin: true,
                opcode: WsOpcode::Binary,
                mask: false,
                payload: b"x".to_vec(),
            },
        );
        send_capture_message(&sender, None, message).await;
        assert!(sender.is_closed());
    }

    // H5: the `ws-connection-status` payload must match the contract in
    // docs/API_SPEC.md §7.3 and packages/shared-types `WsConnectionStatusEvent`
    // ({ sessionId: string; status: "active" | "closed" }).
    #[test]
    fn ws_connection_status_payload_serializes_to_contract() {
        let payload = serde_json::to_value(WsConnectionStatusPayload {
            session_id: "sess-1".to_string(),
            status: WsConnectionStatus::Active,
        })
        .expect("serializes");
        assert_eq!(
            payload,
            serde_json::json!({"sessionId": "sess-1", "status": "active"})
        );

        let payload = serde_json::to_value(WsConnectionStatusPayload {
            session_id: "sess-1".to_string(),
            status: WsConnectionStatus::Closed,
        })
        .expect("serializes");
        assert_eq!(
            payload,
            serde_json::json!({"sessionId": "sess-1", "status": "closed"})
        );
    }

    // H5: the emit helper must fire the `ws-connection-status` event through
    // the shared emitter when one is installed, and stay silent (not panic)
    // when it is absent.
    #[test]
    fn emit_ws_connection_status_fires_through_emitter() {
        use std::sync::{Arc, Mutex};

        let captured: Arc<Mutex<Vec<(String, serde_json::Value)>>> =
            Arc::new(Mutex::new(Vec::new()));
        let captured_clone = Arc::clone(&captured);
        let emitter: crate::BreakpointEventEmitter =
            Arc::new(move |event: &str, payload: serde_json::Value| {
                captured_clone
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .push((event.to_string(), payload));
            });

        emit_ws_connection_status(&Some(emitter), "sess-42", WsConnectionStatus::Closed);

        let events = captured.lock().unwrap_or_else(|e| e.into_inner());
        assert_eq!(events.len(), 1);
        assert_eq!(events[0].0, "ws-connection-status");
        assert_eq!(
            events[0].1,
            serde_json::json!({"sessionId": "sess-42", "status": "closed"})
        );

        // No emitter installed: nothing fires, nothing panics.
        emit_ws_connection_status(&None, "sess-42", WsConnectionStatus::Active);
    }

    #[test]
    fn build_ws_message_text() {
        let frame = WsFrame {
            fin: true,
            opcode: WsOpcode::Text,
            mask: false,
            payload: b"hello world".to_vec(),
        };
        let msg = build_ws_message("sess-1", WsDirection::ClientToServer, &frame);
        assert_eq!(msg.opcode, "text");
        assert_eq!(msg.payload_text, Some("hello world".to_string()));
        assert_eq!(msg.payload_size, 11);
        assert!(msg.fin);
        assert_eq!(msg.direction, "clientToServer");
    }

    // M1: a fragmented Text message split across a multi-byte UTF-8 boundary
    // must be reassembled and decoded as a single message. Per-fragment decoding
    // would fail (the fragment straddling the code point is invalid UTF-8) and
    // yield payload_text = None.
    #[test]
    fn reassembles_fragmented_text_across_multibyte_boundary() {
        let mut assembler = WsMessageAssembler::new();
        // "héllo" — 'é' is U+00E9, encoded as 0xC3 0xA9 (2 bytes).
        let full = "héllo";
        let bytes = full.as_bytes();
        // Split inside the multi-byte sequence: [h, 0xC3] | [0xA9, l, l, o]
        let frag1 = &bytes[..2]; // "h" + first byte of é — invalid UTF-8 alone
        let frag2 = &bytes[2..]; // second byte of é + "llo" — invalid UTF-8 alone

        let start = WsFrame {
            fin: false,
            opcode: WsOpcode::Text,
            mask: false,
            payload: frag1.to_vec(),
        };
        let intermediate = assemble_ws_message(
            "sess-1",
            WsDirection::ServerToClient,
            &start,
            &mut assembler,
        );
        // Start fragment (FIN=false): emitted standalone; its bytes are not
        // valid UTF-8 so payload_text is None — that's expected for a fragment.
        assert!(!intermediate.fin);
        assert_eq!(intermediate.payload_text, None);

        let cont = WsFrame {
            fin: true,
            opcode: WsOpcode::Continuation,
            mask: false,
            payload: frag2.to_vec(),
        };
        let final_msg =
            assemble_ws_message("sess-1", WsDirection::ServerToClient, &cont, &mut assembler);

        // The FIN frame carries the fully reassembled, correctly-decoded message.
        assert!(final_msg.fin);
        assert_eq!(final_msg.opcode, "text");
        assert_eq!(final_msg.payload_text, Some(full.to_string()));
        assert_eq!(final_msg.payload_size, full.len());
        // Under the cap: the capture is complete, no truncation flag.
        assert!(!final_msg.truncated);
        // Assembler returned to idle.
        assert!(assembler.start_opcode.is_none());
    }

    // P2 4.1-7: a fragmented message that exceeds the reassembly cap used to
    // silently emit a partial buffer as if it were the whole message. The final
    // capture must carry truncated=true, and every fragment after the overflow
    // must be dropped so the retained bytes stay an exact prefix of the
    // original message.
    #[test]
    fn reassembly_over_cap_flags_truncated() {
        let mut assembler = WsMessageAssembler::new();
        // START frame fills the buffer exactly up to the cap.
        let start = WsFrame {
            fin: false,
            opcode: WsOpcode::Binary,
            mask: false,
            payload: vec![0u8; MAX_REASSEMBLED_MESSAGE_BYTES],
        };
        let intermediate = assemble_ws_message(
            "sess-1",
            WsDirection::ClientToServer,
            &start,
            &mut assembler,
        );
        assert!(!intermediate.fin);
        assert!(!intermediate.truncated);

        // One byte over the cap flips the flag; this fragment is dropped.
        let cont1 = WsFrame {
            fin: false,
            opcode: WsOpcode::Continuation,
            mask: false,
            payload: b"!".to_vec(),
        };
        let mid = assemble_ws_message(
            "sess-1",
            WsDirection::ClientToServer,
            &cont1,
            &mut assembler,
        );
        assert!(!mid.fin);

        // The final fragment is dropped too (prefix stays exact).
        let cont2 = WsFrame {
            fin: true,
            opcode: WsOpcode::Continuation,
            mask: false,
            payload: b"tail".to_vec(),
        };
        let final_msg = assemble_ws_message(
            "sess-1",
            WsDirection::ClientToServer,
            &cont2,
            &mut assembler,
        );
        assert!(final_msg.fin);
        assert!(final_msg.truncated);
        assert_eq!(final_msg.payload_size, MAX_REASSEMBLED_MESSAGE_BYTES);
        assert_eq!(final_msg.payload_text, None);
        // Assembler returned to idle and cleared the flag.
        assert!(assembler.start_opcode.is_none());
        assert!(!assembler.truncated);
    }

    // M1: a single (unfragmented) Text frame still emits directly with no
    // buffering — the common case must not regress.
    #[test]
    fn unfragmented_text_emits_directly() {
        let mut assembler = WsMessageAssembler::new();
        let frame = WsFrame {
            fin: true,
            opcode: WsOpcode::Text,
            mask: false,
            payload: b"hello".to_vec(),
        };
        let msg = assemble_ws_message(
            "sess-1",
            WsDirection::ClientToServer,
            &frame,
            &mut assembler,
        );
        assert!(msg.fin);
        assert_eq!(msg.payload_text, Some("hello".to_string()));
        assert!(assembler.start_opcode.is_none());
        assert!(assembler.buffer.is_empty());
    }

    // M1: control frames (Close) are never fragmented and pass through
    // unchanged even while a data message is mid-reassembly.
    #[test]
    fn control_frame_passes_through_during_fragmentation() {
        let mut assembler = WsMessageAssembler::new();
        // Start a fragmented Text message.
        let start = WsFrame {
            fin: false,
            opcode: WsOpcode::Text,
            mask: false,
            payload: b"part1".to_vec(),
        };
        let _ = assemble_ws_message(
            "sess-1",
            WsDirection::ServerToClient,
            &start,
            &mut assembler,
        );
        assert!(assembler.start_opcode.is_some());

        // A Close frame arrives interleaved — must emit standalone and NOT reset
        // the in-progress data reassembly.
        let close = WsFrame {
            fin: true,
            opcode: WsOpcode::Close,
            mask: false,
            payload: vec![0x03, 0xE8], // 1000
        };
        let close_msg = assemble_ws_message(
            "sess-1",
            WsDirection::ServerToClient,
            &close,
            &mut assembler,
        );
        assert_eq!(close_msg.opcode, "close");
        // Reassembly state is untouched by the control frame.
        assert!(assembler.start_opcode.is_some());
    }

    #[test]
    fn build_ws_message_binary() {
        let frame = WsFrame {
            fin: true,
            opcode: WsOpcode::Binary,
            mask: false,
            payload: vec![0x00, 0x01, 0x02],
        };
        let msg = build_ws_message("sess-1", WsDirection::ServerToClient, &frame);
        assert_eq!(msg.opcode, "binary");
        assert!(msg.payload_text.is_none());
        assert_eq!(msg.payload_size, 3);
    }

    #[tokio::test]
    async fn write_and_parse_frame_small() {
        let frame = WsFrame {
            fin: true,
            opcode: WsOpcode::Text,
            mask: false,
            payload: b"hello".to_vec(),
        };

        let mut buf = Vec::new();
        write_ws_frame(&mut buf, &frame, false).await.unwrap();

        let mut cursor = std::io::Cursor::new(buf);
        let parsed = parse_ws_frame(&mut cursor).await.unwrap();

        assert!(parsed.fin);
        assert_eq!(parsed.opcode, WsOpcode::Text);
        assert_eq!(parsed.payload, b"hello");
    }

    // Regression for H1: a Close frame forwarded toward the upstream (the proxy
    // acts as the WS *client* to the upstream) must carry the mask bit per RFC
    // 6455 §5.3. The second byte's high bit (0x80) is the mask indicator. The
    // previous implementation routed Close through forward_raw_frame which hard-
    // coded mask_output=false, leaving Close the only unmasked client→upstream
    // frame and breaking the close handshake on strict upstreams.
    #[tokio::test]
    async fn forward_raw_frame_masks_toward_upstream() {
        let close = WsFrame {
            fin: true,
            opcode: WsOpcode::Close,
            mask: false, // parse_ws_frame unsets this; write_ws_frame decides via mask_output
            payload: vec![0x03, 0xe8, b'b', b'y', b'e'], // 1000 + "bye"
        };

        // Forward toward upstream → must be masked.
        let mut upstream_buf = Vec::new();
        forward_raw_frame(&mut upstream_buf, &close, true)
            .await
            .unwrap();
        assert!(
            upstream_buf[1] & 0x80 != 0,
            "client→upstream Close must set the mask bit (got byte {:#04x})",
            upstream_buf[1]
        );
        // Round-trip: re-parsing yields the original Close payload (parse un-masks).
        let mut cursor = std::io::Cursor::new(upstream_buf);
        let reparsed = parse_ws_frame(&mut cursor).await.unwrap();
        assert_eq!(reparsed.opcode, WsOpcode::Close);
        assert_eq!(reparsed.payload, close.payload);

        // Forward toward client → must NOT be masked (server→client).
        let mut client_buf = Vec::new();
        forward_raw_frame(&mut client_buf, &close, false)
            .await
            .unwrap();
        assert!(
            client_buf[1] & 0x80 == 0,
            "server→client Close must NOT set the mask bit (got byte {:#04x})",
            client_buf[1]
        );
    }

    #[tokio::test]
    async fn write_and_parse_frame_medium() {
        let payload = vec![0xABu8; 200];
        let frame = WsFrame {
            fin: true,
            opcode: WsOpcode::Binary,
            mask: false,
            payload,
        };

        let mut buf = Vec::new();
        write_ws_frame(&mut buf, &frame, false).await.unwrap();

        let mut cursor = std::io::Cursor::new(buf);
        let parsed = parse_ws_frame(&mut cursor).await.unwrap();

        assert_eq!(parsed.payload.len(), 200);
        assert!(parsed.payload.iter().all(|&b| b == 0xAB));
    }

    // ----- H10: parse_ws_frame must distinguish clean EOF from protocol errors -----

    #[tokio::test]
    async fn parse_ws_frame_eof_is_clean_close() {
        // Empty stream → EOF, not a protocol violation.
        let mut cursor = std::io::Cursor::new(Vec::<u8>::new());
        let result = parse_ws_frame(&mut cursor).await;
        assert!(
            result.is_err(),
            "EOF must surface as Err so the relay can treat it as a clean close"
        );
        let err = result.unwrap_err();
        assert!(
            is_clean_eof(&err),
            "EOF must be classified as clean EOF, got {:?}",
            err
        );
        assert!(
            !is_ws_protocol_error(&err),
            "EOF must NOT be classified as a WS protocol error"
        );
    }

    #[tokio::test]
    async fn parse_ws_frame_eof_from_partial_header_is_clean_close() {
        // A single byte (incomplete header) also yields UnexpectedEof from
        // read_exact, which is a clean close, not a protocol violation.
        let mut cursor = std::io::Cursor::new(vec![0x81u8]);
        let result = parse_ws_frame(&mut cursor).await;
        assert!(result.is_err());
        let err = result.unwrap_err();
        assert!(
            is_clean_eof(&err),
            "partial-header EOF must be classified as clean EOF, got {:?}",
            err
        );
    }

    #[tokio::test]
    async fn parse_ws_frame_reserved_opcode_is_protocol_error() {
        // FIN=1, RSV bits clear, reserved opcode 0x03 → exercises the
        // opcode-3-7 branch in parse_ws_frame (RFC 6455 §5.2). RSV bits MUST be
        // clear here so the RSV-bit check returns first; otherwise this test
        // would exit on the RSV path and never reach the opcode-3-7 branch.
        // Bytes: [0x83, 0x00] (FIN=1, opcode=3 reserved, len=0).
        let bytes = vec![0b1000_0011u8, 0x00];
        let mut cursor = std::io::Cursor::new(bytes);
        let result = parse_ws_frame(&mut cursor).await;
        assert!(result.is_err(), "reserved opcode must error");
        let err = result.unwrap_err();
        assert!(
            is_ws_protocol_error(&err),
            "reserved opcode must be a WS protocol error, got {:?}",
            err
        );
        assert!(
            !is_clean_eof(&err),
            "protocol error must NOT be classified as clean EOF"
        );
    }

    #[tokio::test]
    async fn parse_ws_frame_fragmented_control_is_protocol_error() {
        // FIN=0, opcode=9 (Ping) → fragmented control frame, protocol violation.
        let bytes = vec![0b0000_1001u8, 0x00];
        let mut cursor = std::io::Cursor::new(bytes);
        let result = parse_ws_frame(&mut cursor).await;
        assert!(result.is_err());
        let err = result.unwrap_err();
        assert!(
            is_ws_protocol_error(&err),
            "fragmented control frame must be a WS protocol error, got {:?}",
            err
        );
    }

    #[tokio::test]
    async fn parse_ws_frame_oversized_control_is_protocol_error() {
        // FIN=1, opcode=9 (Ping), len=126 (extended, > 125) → oversized control.
        let bytes = vec![0b1000_1001u8, 126, 0x00, 0x80]; // len = 128
        let mut cursor = std::io::Cursor::new(bytes);
        let result = parse_ws_frame(&mut cursor).await;
        // Either errors as protocol error (length check) or as clean EOF
        // (can't read 128 payload bytes). The length check happens before the
        // payload read, so it must be the protocol error.
        assert!(result.is_err());
        let err = result.unwrap_err();
        assert!(
            is_ws_protocol_error(&err),
            "oversized control frame must be a WS protocol error, got {:?}",
            err
        );
    }

    #[tokio::test]
    async fn parse_ws_frame_rsv_bit_set_is_protocol_error() {
        // FIN=1, RSV1=1, opcode=0x01 (Text), len=0 → RSV1 set without extension.
        // RFC 6455 §5.2: a reserved bit set without negotiation is a protocol
        // error. This test documents/drives the RSV validation.
        let bytes = vec![0b1100_0001u8, 0x00];
        let mut cursor = std::io::Cursor::new(bytes);
        let result = parse_ws_frame(&mut cursor).await;
        assert!(result.is_err(), "RSV1 set without extension must error");
        let err = result.unwrap_err();
        assert!(
            is_ws_protocol_error(&err),
            "RSV bit set must be a WS protocol error, got {:?}",
            err
        );
    }

    // ----- H10: relay answers Close(1002) on protocol error, not on clean EOF -----

    /// Read exactly the bytes of one small unmasked WS frame and parse it.
    async fn read_one_frame<R: AsyncReadExt + Unpin>(reader: &mut R) -> WsFrame {
        parse_ws_frame(reader).await.expect("expected a frame")
    }

    #[tokio::test]
    async fn relay_answers_close_1002_on_client_protocol_error() {
        // The relay reads `client_inner`; data it reads comes from writes on the
        // paired `client_outer`. Writes by the relay onto `client_inner` are
        // observable by reading `client_outer`.
        let (mut client_outer, mut client_inner) = tokio::io::duplex(64);
        let (mut upstream_outer, mut upstream_inner) = tokio::io::duplex(64);

        // Feed a reserved-opcode frame from the client, then close the client
        // write side so the relay's next read hits clean EOF.
        client_outer
            .write_all(&[0b1000_0011u8, 0x00])
            .await
            .unwrap();
        client_outer.shutdown().await.unwrap();
        // Upstream writes nothing; close its write side so the relay's upstream
        // read hits clean EOF and upstream_done flips.
        upstream_outer.shutdown().await.unwrap();

        let (tx, mut rx) = mpsc::channel::<WsMessageData>(16);
        let mut inject_rx = mpsc::channel::<WsInjectRequest>(WS_INJECT_CHANNEL_CAPACITY).1;

        tokio::time::timeout(
            Duration::from_secs(2),
            relay_websocket_frames(
                &mut client_inner,
                &mut upstream_inner,
                "sess-proto-client",
                &tx,
                &mut inject_rx,
            ),
        )
        .await
        .expect("relay should end, not hang");

        // The relay should have written a Close(1002) back to the client
        // (observable on client_outer).
        let answered = read_one_frame(&mut client_outer).await;
        assert_eq!(answered.opcode, WsOpcode::Close);
        assert!(answered.fin);
        assert_eq!(answered.payload.len(), 2);
        assert_eq!(
            u16::from_be_bytes([answered.payload[0], answered.payload[1]]),
            1002
        );

        let mut emitted = 0;
        while rx.try_recv().is_ok() {
            emitted += 1;
        }
        // A protocol-violating frame is rejected by parse_ws_frame before it is
        // ever parsed into a WsFrame, so no WsMessageData is emitted for it.
        // The protocol error is signalled via the Close(1002) answer instead.
        assert_eq!(
            emitted, 0,
            "a rejected protocol-violating frame must not be emitted as a message"
        );
    }

    #[tokio::test]
    async fn relay_answers_close_1002_on_upstream_protocol_error() {
        // Upstream sends a frame with RSV1 set (no extension) → protocol error.
        // The relay must answer upstream with a Close(1002) before ending.
        let (mut client_outer, mut client_inner) = tokio::io::duplex(64);
        let (mut upstream_outer, mut upstream_inner) = tokio::io::duplex(64);

        upstream_outer
            .write_all(&[0b1100_0001u8, 0x00])
            .await
            .unwrap();
        upstream_outer.shutdown().await.unwrap();
        client_outer.shutdown().await.unwrap();

        let (tx, _rx) = mpsc::channel::<WsMessageData>(16);
        let mut inject_rx = mpsc::channel::<WsInjectRequest>(WS_INJECT_CHANNEL_CAPACITY).1;

        tokio::time::timeout(
            Duration::from_secs(2),
            relay_websocket_frames(
                &mut client_inner,
                &mut upstream_inner,
                "sess-proto-upstream",
                &tx,
                &mut inject_rx,
            ),
        )
        .await
        .expect("relay should end, not hang");

        // The Close(1002) answer to upstream is observable on upstream_outer.
        let answered = read_one_frame(&mut upstream_outer).await;
        assert_eq!(answered.opcode, WsOpcode::Close);
        assert_eq!(
            u16::from_be_bytes([answered.payload[0], answered.payload[1]]),
            1002
        );
    }

    #[tokio::test]
    async fn relay_clean_eof_does_not_answer_close() {
        // Both peers simply close their write sides (clean EOF). The relay must
        // NOT write a Close(1002) answer — it should just end.
        let (mut client_outer, mut client_inner) = tokio::io::duplex(64);
        let (mut upstream_outer, mut upstream_inner) = tokio::io::duplex(64);

        client_outer.shutdown().await.unwrap();
        upstream_outer.shutdown().await.unwrap();

        let (tx, _rx) = mpsc::channel::<WsMessageData>(16);
        let mut inject_rx = mpsc::channel::<WsInjectRequest>(WS_INJECT_CHANNEL_CAPACITY).1;

        tokio::time::timeout(
            Duration::from_secs(2),
            relay_websocket_frames(
                &mut client_inner,
                &mut upstream_inner,
                "sess-clean-eof",
                &tx,
                &mut inject_rx,
            ),
        )
        .await
        .expect("relay should end on clean EOF, not hang");

        // On a clean EOF the relay must NOT write a Close(1002) answer. A
        // Close frame is at least 2 bytes, so any bytes here would be a
        // violation; we assert the read either times out (relay wrote nothing)
        // or yields no data.
        let mut out = [0u8; 8];
        let read_result =
            tokio::time::timeout(Duration::from_millis(150), client_outer.read(&mut out)).await;
        match read_result {
            Err(_) => { /* timed out: relay wrote nothing — expected */ }
            Ok(Ok(0)) => { /* EOF: relay wrote nothing — expected */ }
            Ok(Ok(n)) => panic!(
                "clean EOF must not produce a Close frame, got {n} bytes: {:?}",
                &out[..n]
            ),
            Ok(Err(e)) => panic!("unexpected read error: {e}"),
        }
    }

    // ----- P1-1: inter-frame silence vs in-flight frame stall -----

    #[tokio::test]
    async fn partially_received_frame_survives_a_cancelled_parse_attempt() {
        // Cancellation safety: the relay's select! drops an in-progress
        // read_ws_frame whenever another arm wins. Bytes already staged into
        // the caller-owned buffer must survive; here the first header byte
        // was consumed by a (dropped) attempt and the rest arrives after.
        let (mut outer, mut inner) = tokio::io::duplex(64);
        let mut buf = vec![0x81]; // FIN+Text header byte, staged by a dropped future
        outer.write_all(&[0x02, b'h', b'i']).await.unwrap();

        let frame = read_ws_frame(&mut inner, &mut buf).await.unwrap();
        assert_eq!(frame.opcode, WsOpcode::Text);
        assert!(frame.fin);
        assert_eq!(frame.payload, b"hi");
        assert!(
            buf.is_empty(),
            "consumed bytes must be drained from the buffer"
        );
    }

    #[tokio::test]
    async fn buffered_leftover_bytes_feed_the_next_frame() {
        // Two frames arriving in one read: the first parse must consume only
        // its own bytes and leave frame #2 staged for the next call.
        let (mut outer, mut inner) = tokio::io::duplex(64);
        let mut buf = Vec::new();
        outer
            .write_all(&[0x81, 1, b'a', 0x81, 1, b'b'])
            .await
            .unwrap();

        let first = read_ws_frame(&mut inner, &mut buf).await.unwrap();
        assert_eq!(first.payload, b"a");
        let second = read_ws_frame(&mut inner, &mut buf).await.unwrap();
        assert_eq!(second.payload, b"b");
        assert!(buf.is_empty());
    }

    #[tokio::test]
    async fn relay_survives_inter_frame_silence_longer_than_frame_read_timeout() {
        // P1-1: waiting for the FIRST byte of the next frame header is a normal
        // silence period. With the frame-boundary idle ceiling at 500ms and the
        // in-flight frame read timeout at 100ms, a 300ms silence between two
        // frames must NOT terminate the relay — under the old behavior every
        // read (including the header wait) used the 100ms timeout, so this
        // test would have lost the second frame.
        let _ws_lock = crate::WS_TIMEOUT_TEST_LOCK.lock().await;
        let _idle = crate::override_timeout_for_test(
            crate::TimeoutKind::WsFrameIdle,
            Duration::from_millis(500),
        );
        let _frame_read = crate::override_timeout_for_test(
            crate::TimeoutKind::WsFrameRead,
            Duration::from_millis(100),
        );

        let (mut client_outer, client_inner) = tokio::io::duplex(64);
        let (upstream_outer, upstream_inner) = tokio::io::duplex(64);

        let text_frame = |payload: &[u8]| -> Vec<u8> {
            let mut bytes = vec![0b1000_0001u8, payload.len() as u8];
            bytes.extend_from_slice(payload);
            bytes
        };

        client_outer.write_all(&text_frame(b"m1")).await.unwrap();
        // Silence for longer than the frame-read timeout...
        tokio::time::sleep(Duration::from_millis(300)).await;
        // ...then another frame on the same connection.
        client_outer.write_all(&text_frame(b"m2")).await.unwrap();

        let (tx, mut rx) = mpsc::channel::<WsMessageData>(16);
        let mut inject_rx = mpsc::channel::<WsInjectRequest>(WS_INJECT_CHANNEL_CAPACITY).1;

        let relay = tokio::spawn(async move {
            // Upstream stays silent; its side ends via the idle ceiling.
            let mut client_inner = client_inner;
            let mut upstream_inner = upstream_inner;
            relay_websocket_frames(
                &mut client_inner,
                &mut upstream_inner,
                "sess-idle-between-frames",
                &tx,
                &mut inject_rx,
            )
            .await;
        });

        let mut payloads = Vec::new();
        for _ in 0..2 {
            let msg = tokio::time::timeout(Duration::from_secs(2), rx.recv())
                .await
                .expect("relay must deliver both frames across the silence gap")
                .expect("channel open");
            payloads.push(msg.payload_text.expect("text frame payload"));
        }
        assert_eq!(payloads, ["m1", "m2"]);

        relay.abort();
        drop(client_outer);
        drop(upstream_outer);
    }

    #[tokio::test]
    async fn relay_ends_when_in_flight_frame_stalls_mid_header() {
        // P1-1: once the first header byte has arrived the frame is in flight,
        // so a stall is bounded by the SHORT frame-read timeout, not the
        // minutes-level idle ceiling. The client sends one header byte and then
        // goes quiet; the relay must end quickly (frame-read timeout + close
        // grace), not hang for the idle ceiling.
        let _ws_lock = crate::WS_TIMEOUT_TEST_LOCK.lock().await;
        let _frame_read = crate::override_timeout_for_test(
            crate::TimeoutKind::WsFrameRead,
            Duration::from_millis(150),
        );
        let _grace = crate::override_timeout_for_test(
            crate::TimeoutKind::WsCloseGrace,
            Duration::from_millis(200),
        );

        let (mut client_outer, mut client_inner) = tokio::io::duplex(64);
        let (upstream_outer, mut upstream_inner) = tokio::io::duplex(64);

        // Only the first byte of a Text frame header, then nothing.
        client_outer.write_all(&[0x81]).await.unwrap();

        let (tx, _rx) = mpsc::channel::<WsMessageData>(16);
        let mut inject_rx = mpsc::channel::<WsInjectRequest>(WS_INJECT_CHANNEL_CAPACITY).1;

        // Outer bound is deliberately far above the expected ~350ms
        // (150ms frame-read + 200ms close grace): it exists to catch a HANG,
        // not to measure the deadline precisely, so it must absorb scheduler
        // jitter when the whole suite runs in parallel.
        tokio::time::timeout(
            Duration::from_secs(5),
            relay_websocket_frames(
                &mut client_inner,
                &mut upstream_inner,
                "sess-mid-frame-stall",
                &tx,
                &mut inject_rx,
            ),
        )
        .await
        .expect("relay must end after an in-flight frame stalls, not hang");

        drop(client_outer);
        drop(upstream_outer);
    }

    #[tokio::test]
    async fn relay_forwards_legitimate_close_without_double_answer() {
        // Client sends a legitimate Close frame (code 1000). The relay must
        // forward it to upstream as-is and NOT synthesize a Close(1002).
        let (mut client_outer, mut client_inner) = tokio::io::duplex(64);
        let (mut upstream_outer, mut upstream_inner) = tokio::io::duplex(64);

        let close = WsFrame {
            fin: true,
            opcode: WsOpcode::Close,
            mask: false,
            payload: 1000u16.to_be_bytes().to_vec(),
        };
        let mut buf = Vec::new();
        write_ws_frame(&mut buf, &close, false).await.unwrap();
        client_outer.write_all(&buf).await.unwrap();
        // Close both write sides so the relay's reads hit EOF and it exits.
        client_outer.shutdown().await.unwrap();
        upstream_outer.shutdown().await.unwrap();

        let (tx, _rx) = mpsc::channel::<WsMessageData>(16);
        let mut inject_rx = mpsc::channel::<WsInjectRequest>(WS_INJECT_CHANNEL_CAPACITY).1;

        tokio::time::timeout(
            Duration::from_secs(2),
            relay_websocket_frames(
                &mut client_inner,
                &mut upstream_inner,
                "sess-legit-close",
                &tx,
                &mut inject_rx,
            ),
        )
        .await
        .expect("relay should end after forwarding Close, not hang");

        // The forwarded Close lands on the upstream read side (upstream_outer).
        let forwarded = read_one_frame(&mut upstream_outer).await;
        assert_eq!(forwarded.opcode, WsOpcode::Close);
        assert_eq!(
            u16::from_be_bytes([forwarded.payload[0], forwarded.payload[1]]),
            1000,
            "legitimate Close(1000) must be forwarded unchanged, not replaced with 1002"
        );
    }

    // ----- H9: on Close, relay shuts down the peer writer + honors grace -----

    #[tokio::test]
    async fn relay_terminates_via_close_grace_without_peer_closeback() {
        // Upstream sends a Close and then NEVER closebacks (keeps its read side
        // open, no FIN, no further frames). The client likewise stays open and
        // sends nothing. Without the close-grace timeout the relay would block
        // on the client read forever. The grace deadline must force termination.
        // The integration twin of this test (tests.rs) arms the same global
        // close-grace slot, so the two serialize on the WS timeout lock
        // instead of fighting over it when run in parallel.
        let _ws_lock = crate::WS_TIMEOUT_TEST_LOCK.lock().await;
        let _guard = crate::override_timeout_for_test(
            crate::TimeoutKind::WsCloseGrace,
            Duration::from_millis(300),
        );

        let (client_outer, mut client_inner) = tokio::io::duplex(64);
        let (mut upstream_outer, mut upstream_inner) = tokio::io::duplex(64);

        // Upstream sends a Close(1000) then sits silent. Do NOT shutdown
        // upstream_outer — that would produce a clean EOF and the relay would
        // exit regardless of the grace fix.
        let close = WsFrame {
            fin: true,
            opcode: WsOpcode::Close,
            mask: false,
            payload: 1000u16.to_be_bytes().to_vec(),
        };
        let mut buf = Vec::new();
        write_ws_frame(&mut buf, &close, false).await.unwrap();
        upstream_outer.write_all(&buf).await.unwrap();

        let (tx, _rx) = mpsc::channel::<WsMessageData>(16);
        let mut inject_rx = mpsc::channel::<WsInjectRequest>(WS_INJECT_CHANNEL_CAPACITY).1;

        // Outer bound well beyond the 150ms grace, far short of the 30s frame
        // read timeout a hung relay would hit.
        let result = tokio::time::timeout(
            Duration::from_secs(2),
            relay_websocket_frames(
                &mut client_inner,
                &mut upstream_inner,
                "sess-grace",
                &tx,
                &mut inject_rx,
            ),
        )
        .await;

        // The relay MUST terminate (grace fired). Hold the outer handles open
        // for the duration so neither side sees a clean EOF from us.
        let _ = client_outer;
        let _ = upstream_outer;

        assert!(
            result.is_ok(),
            "relay must terminate via close-grace timeout even without peer closeback"
        );
    }

    #[tokio::test]
    async fn relay_shutdowns_peer_writer_on_close() {
        // When the client sends a Close, the relay must shutdown the upstream
        // writer (its write side toward upstream) so a compliant upstream sees
        // its peer close. We observe this on upstream_outer as a clean EOF
        // (read returns 0) AFTER the forwarded Close frame is read.
        // No grace override needed here: we observe the writer shutdown (which
        // happens before any grace elapses) and then abort the relay task, so
        // the default grace value is irrelevant.

        let (mut client_outer, mut client_inner) = tokio::io::duplex(64);
        let (mut upstream_outer, mut upstream_inner) = tokio::io::duplex(64);

        let close = WsFrame {
            fin: true,
            opcode: WsOpcode::Close,
            mask: false,
            payload: 1000u16.to_be_bytes().to_vec(),
        };
        let mut buf = Vec::new();
        write_ws_frame(&mut buf, &close, false).await.unwrap();
        client_outer.write_all(&buf).await.unwrap();
        // Do NOT shutdown client_outer here — we want to confirm the relay's
        // OWN shutdown of the upstream writer is observable.

        let (tx, _rx) = mpsc::channel::<WsMessageData>(16);
        let mut inject_rx = mpsc::channel::<WsInjectRequest>(WS_INJECT_CHANNEL_CAPACITY).1;

        // The relay will: forward Close to upstream, shutdown upstream writer,
        // arm grace. Since neither side ever EOFs naturally (both outer halves
        // stay open), the relay exits via the grace timeout (5s is too long to
        // wait in a unit test, so we bound the whole thing and just observe the
        // forwarded Close + the writer shutdown within a short window).
        let relay_task = tokio::spawn(async move {
            relay_websocket_frames(
                &mut client_inner,
                &mut upstream_inner,
                "sess-peer-shutdown",
                &tx,
                &mut inject_rx,
            )
            .await;
        });

        // Read the forwarded Close frame on the upstream side.
        let forwarded = read_one_frame(&mut upstream_outer).await;
        assert_eq!(forwarded.opcode, WsOpcode::Close);

        // The relay shut down the upstream writer → the next read on
        // upstream_outer must yield clean EOF (0 bytes) promptly.
        let mut probe = [0u8; 4];
        let read_result =
            tokio::time::timeout(Duration::from_millis(500), upstream_outer.read(&mut probe))
                .await
                .expect("upstream writer should be shut down promptly");
        match read_result {
            Ok(0) => { /* clean EOF from relay's shutdown — expected */ }
            Ok(n) => panic!(
                "expected clean EOF after relay shut down upstream writer, got {n} bytes: {:?}",
                &probe[..n]
            ),
            Err(e) => panic!("unexpected read error after relay shutdown: {e}"),
        }

        relay_task.abort();
        let _ = client_outer;
    }

    // -----------------------------------------------------------------------
    // P0-2: bounded, progress-aware WebSocket relay writes
    // -----------------------------------------------------------------------

    /// Encode a short unmasked client->proxy text frame (payload <= 125 bytes).
    fn raw_unmasked_text_frame(payload_len: usize) -> Vec<u8> {
        assert!(payload_len <= 125, "helper only encodes short frames");
        let mut bytes = vec![0x81, payload_len as u8];
        bytes.extend(std::iter::repeat_n(b'x', payload_len));
        bytes
    }

    /// Upstream whose write half accepts frames but never completes
    /// `shutdown()` (e.g. a pending FIN / close_notify when the peer stopped
    /// reading). The relay must not park in the half-close path.
    struct ShutdownStalledUpstream;

    impl AsyncRead for ShutdownStalledUpstream {
        fn poll_read(
            self: Pin<&mut Self>,
            _cx: &mut Context<'_>,
            _buf: &mut ReadBuf<'_>,
        ) -> Poll<std::io::Result<()>> {
            Poll::Pending
        }
    }

    impl AsyncWrite for ShutdownStalledUpstream {
        fn poll_write(
            self: Pin<&mut Self>,
            _cx: &mut Context<'_>,
            buf: &[u8],
        ) -> Poll<std::io::Result<usize>> {
            Poll::Ready(Ok(buf.len()))
        }

        fn poll_flush(self: Pin<&mut Self>, _cx: &mut Context<'_>) -> Poll<std::io::Result<()>> {
            Poll::Ready(Ok(()))
        }

        fn poll_shutdown(self: Pin<&mut Self>, _cx: &mut Context<'_>) -> Poll<std::io::Result<()>> {
            Poll::Pending
        }
    }

    #[tokio::test]
    async fn relay_ends_when_upstream_stops_reading_client_frames() {
        // The client sends a 100-byte text frame; forwarding it masked needs
        // 2 + 4 + 100 bytes. The upstream only buffers 16 bytes and never
        // reads, so before P0-2 the relay's select! branch body parked in
        // write_all forever (holding the connection permit). The relay runs in
        // its own task holding a connection-slot permit (mirroring the
        // ws_upgrade relay task) so we can assert the task/permit are released.
        let _ws_lock = crate::WS_TIMEOUT_TEST_LOCK.lock().await;
        let _idle = crate::override_timeout_for_test(
            crate::TimeoutKind::WsFrameIdle,
            Duration::from_millis(150),
        );

        let (mut client_outer, mut client_inner) = tokio::io::duplex(256);
        let (upstream_outer, mut upstream_inner) = tokio::io::duplex(16);
        client_outer
            .write_all(&raw_unmasked_text_frame(100))
            .await
            .unwrap();

        let (tx, _rx) = mpsc::channel::<WsMessageData>(16);
        let mut inject_rx = mpsc::channel::<WsInjectRequest>(WS_INJECT_CHANNEL_CAPACITY).1;

        let started = std::time::Instant::now();
        let semaphore = Arc::new(tokio::sync::Semaphore::new(1));
        let permit = semaphore.clone().acquire_owned().await.unwrap();
        let relay_task = tokio::spawn(async move {
            let _permit = permit;
            relay_websocket_frames(
                &mut client_inner,
                &mut upstream_inner,
                "sess-write-stall-upstream",
                &tx,
                &mut inject_rx,
            )
            .await;
        });
        let result = tokio::time::timeout(Duration::from_secs(2), relay_task).await;
        let elapsed = started.elapsed();

        // Hold both outer handles open for the duration so the relay cannot
        // end early via a clean EOF; only the stalled write can end it.
        let _ = client_outer;
        let _ = upstream_outer;

        assert!(
            result.is_ok(),
            "relay must not hang when the upstream stops reading client frames"
        );
        assert!(result.unwrap().is_ok(), "relay task must not panic");
        assert!(
            elapsed >= Duration::from_millis(100) && elapsed < Duration::from_secs(1),
            "stalled write must end the relay within the write-stall bound, took {elapsed:?}"
        );
        assert_eq!(
            semaphore.available_permits(),
            1,
            "the connection-slot permit must be released once the relay task returns"
        );
    }

    #[tokio::test]
    async fn relay_ends_when_client_stops_reading_upstream_frames() {
        // Mirror of the previous test: the upstream sends a server->client
        // frame, the client only buffers 16 bytes and never reads. The relay
        // must return within the bounded write window instead of parking in
        // forward_raw_frame.
        let _ws_lock = crate::WS_TIMEOUT_TEST_LOCK.lock().await;
        let _idle = crate::override_timeout_for_test(
            crate::TimeoutKind::WsFrameIdle,
            Duration::from_millis(150),
        );

        let (client_outer, mut client_inner) = tokio::io::duplex(16);
        let (mut upstream_outer, mut upstream_inner) = tokio::io::duplex(256);
        upstream_outer
            .write_all(&raw_unmasked_text_frame(100))
            .await
            .unwrap();

        let (tx, _rx) = mpsc::channel::<WsMessageData>(16);
        let mut inject_rx = mpsc::channel::<WsInjectRequest>(WS_INJECT_CHANNEL_CAPACITY).1;

        let started = std::time::Instant::now();
        let result = tokio::time::timeout(
            Duration::from_secs(2),
            relay_websocket_frames(
                &mut client_inner,
                &mut upstream_inner,
                "sess-write-stall-client",
                &tx,
                &mut inject_rx,
            ),
        )
        .await;
        let elapsed = started.elapsed();

        let _ = client_outer;
        let _ = upstream_outer;

        assert!(
            result.is_ok(),
            "relay must not hang when the client stops reading upstream frames"
        );
        assert!(
            elapsed >= Duration::from_millis(100) && elapsed < Duration::from_secs(1),
            "stalled write must end the relay within the write-stall bound, took {elapsed:?}"
        );
    }

    #[tokio::test]
    async fn relay_ends_when_close_frame_forward_write_stalls() {
        // Client sends a legitimate Close frame; the relay forwards it masked
        // (2 + 4 + 2 = 8 bytes) to an upstream that buffers only 4 bytes and
        // never reads. The close-frame write must also be bounded: before
        // P0-2 this `let _ = forward_raw_frame(...).await` sat in write_all
        // before the grace deadline was even armed.
        let _ws_lock = crate::WS_TIMEOUT_TEST_LOCK.lock().await;
        let _idle = crate::override_timeout_for_test(
            crate::TimeoutKind::WsFrameIdle,
            Duration::from_millis(150),
        );

        let (mut client_outer, mut client_inner) = tokio::io::duplex(64);
        let (upstream_outer, mut upstream_inner) = tokio::io::duplex(4);
        // Close(1000), unmasked as a client frame enters the proxy.
        client_outer
            .write_all(&[0x88, 0x02, 0x03, 0xE8])
            .await
            .unwrap();

        let (tx, _rx) = mpsc::channel::<WsMessageData>(16);
        let mut inject_rx = mpsc::channel::<WsInjectRequest>(WS_INJECT_CHANNEL_CAPACITY).1;

        let started = std::time::Instant::now();
        let result = tokio::time::timeout(
            Duration::from_secs(2),
            relay_websocket_frames(
                &mut client_inner,
                &mut upstream_inner,
                "sess-close-write-stall",
                &tx,
                &mut inject_rx,
            ),
        )
        .await;
        let elapsed = started.elapsed();

        let _ = client_outer;
        let _ = upstream_outer;

        assert!(
            result.is_ok(),
            "relay must not hang forwarding a Close frame to a non-reading peer"
        );
        assert!(
            elapsed >= Duration::from_millis(100) && elapsed < Duration::from_secs(1),
            "stalled Close forward must end the relay within the write-stall bound, took {elapsed:?}"
        );
    }

    #[tokio::test]
    async fn relay_ends_when_protocol_error_close_answer_stalls() {
        // A protocol violation makes the relay synthesize Close(1002) toward
        // the violating peer. That write is inside the select! branch body as
        // well; if the offending peer has stopped reading, it must be bounded
        // (previously `let _ = write_ws_frame(...).await` could park forever).
        let _ws_lock = crate::WS_TIMEOUT_TEST_LOCK.lock().await;
        let _idle = crate::override_timeout_for_test(
            crate::TimeoutKind::WsFrameIdle,
            Duration::from_millis(150),
        );

        // 0x83 = FIN + reserved opcode 3 → protocol error. Two bytes fit the
        // tiny destination buffer, but the Close(1002) answer (4 unmasked bytes
        // toward the client, 8 masked bytes toward upstream) cannot.
        for offender_is_client in [true, false] {
            let (client_cap, upstream_cap) = if offender_is_client { (2, 64) } else { (64, 4) };
            let (mut client_outer, mut client_inner) = tokio::io::duplex(client_cap);
            let (mut upstream_outer, mut upstream_inner) = tokio::io::duplex(upstream_cap);
            if offender_is_client {
                client_outer.write_all(&[0x83, 0x00]).await.unwrap();
            } else {
                upstream_outer.write_all(&[0x83, 0x00]).await.unwrap();
            }

            let (tx, _rx) = mpsc::channel::<WsMessageData>(16);
            let mut inject_rx = mpsc::channel::<WsInjectRequest>(WS_INJECT_CHANNEL_CAPACITY).1;

            let started = std::time::Instant::now();
            let result = tokio::time::timeout(
                Duration::from_secs(2),
                relay_websocket_frames(
                    &mut client_inner,
                    &mut upstream_inner,
                    "sess-close-answer-stall",
                    &tx,
                    &mut inject_rx,
                ),
            )
            .await;
            let elapsed = started.elapsed();

            let _ = (client_outer, upstream_outer);

            assert!(
                result.is_ok(),
                "relay must not hang writing Close(1002) (offender_is_client={offender_is_client})"
            );
            assert!(
                elapsed >= Duration::from_millis(100) && elapsed < Duration::from_secs(1),
                "stalled Close(1002) answer must be bounded (offender_is_client={offender_is_client}), took {elapsed:?}"
            );
        }
    }

    #[tokio::test]
    async fn relay_ends_when_half_close_shutdown_stalls() {
        // Client sends Close; the upstream write half accepts the forwarded
        // Close frame but its shutdown never completes. The relay must bound
        // the shutdown instead of parking in `shutdown().await` forever after
        // the Close has already been forwarded.
        let _ws_lock = crate::WS_TIMEOUT_TEST_LOCK.lock().await;
        let _idle = crate::override_timeout_for_test(
            crate::TimeoutKind::WsFrameIdle,
            Duration::from_millis(150),
        );

        let (mut client_outer, mut client_inner) = tokio::io::duplex(64);
        client_outer
            .write_all(&[0x88, 0x02, 0x03, 0xE8])
            .await
            .unwrap();

        let (tx, _rx) = mpsc::channel::<WsMessageData>(16);
        let mut inject_rx = mpsc::channel::<WsInjectRequest>(WS_INJECT_CHANNEL_CAPACITY).1;

        let started = std::time::Instant::now();
        let result = tokio::time::timeout(
            Duration::from_secs(2),
            relay_websocket_frames(
                &mut client_inner,
                &mut ShutdownStalledUpstream,
                "sess-shutdown-stall",
                &tx,
                &mut inject_rx,
            ),
        )
        .await;
        let elapsed = started.elapsed();

        let _ = client_outer;

        assert!(
            result.is_ok(),
            "relay must not hang when a WS half-close shutdown stalls"
        );
        assert!(
            elapsed >= Duration::from_millis(100) && elapsed < Duration::from_secs(1),
            "stalled WS shutdown must end the relay within the write-stall bound, took {elapsed:?}"
        );
    }

    #[tokio::test]
    async fn relay_ends_when_injected_frame_write_stalls() {
        // Injected frames are written synchronously inside the select! branch
        // body too. Both directions must be bounded when the destination peer
        // has stopped reading.
        let _ws_lock = crate::WS_TIMEOUT_TEST_LOCK.lock().await;
        let _idle = crate::override_timeout_for_test(
            crate::TimeoutKind::WsFrameIdle,
            Duration::from_millis(150),
        );

        for direction in [WsDirection::ClientToServer, WsDirection::ServerToClient] {
            // Shrink ONLY the destination's buffer: the injected 100-byte
            // frame cannot fit, and nobody reads that side.
            let (client_cap, upstream_cap) = match direction {
                WsDirection::ClientToServer => (256, 16),
                WsDirection::ServerToClient => (16, 256),
            };
            let (client_outer, mut client_inner) = tokio::io::duplex(client_cap);
            let (upstream_outer, mut upstream_inner) = tokio::io::duplex(upstream_cap);

            let (tx, _rx) = mpsc::channel::<WsMessageData>(16);
            let (inject_tx, mut inject_rx) =
                mpsc::channel::<WsInjectRequest>(WS_INJECT_CHANNEL_CAPACITY);
            inject_tx
                .send(WsInjectRequest {
                    direction,
                    opcode: WsOpcode::Text,
                    payload: "x".repeat(100),
                    fin: true,
                })
                .await
                .unwrap();
            drop(inject_tx);

            let started = std::time::Instant::now();
            let result = tokio::time::timeout(
                Duration::from_secs(2),
                relay_websocket_frames(
                    &mut client_inner,
                    &mut upstream_inner,
                    "sess-inject-write-stall",
                    &tx,
                    &mut inject_rx,
                ),
            )
            .await;
            let elapsed = started.elapsed();

            let _ = (client_outer, upstream_outer);

            assert!(
                result.is_ok(),
                "relay must not hang when an injected {direction:?} frame write stalls"
            );
            assert!(
                elapsed >= Duration::from_millis(100) && elapsed < Duration::from_secs(1),
                "stalled injected write toward {direction:?} must be bounded, took {elapsed:?}"
            );
        }
    }

    #[tokio::test]
    async fn relay_survives_slow_progressing_frame_write() {
        // P0-2 + H4 I1: the upstream drains 4 bytes every 20ms while the
        // write-stall window is 120ms. Forwarding the masked 106-byte frame
        // takes ~400ms (over 3x the window), yet every write makes progress
        // inside the window. A naive "whole frame must finish within the
        // idle timeout" bound would cut the connection off mid-frame; the
        // relay must deliver the complete frame and not classify it as idle.
        let _ws_lock = crate::WS_TIMEOUT_TEST_LOCK.lock().await;
        let _idle = crate::override_timeout_for_test(
            crate::TimeoutKind::WsFrameIdle,
            Duration::from_millis(120),
        );

        let (mut client_outer, mut client_inner) = tokio::io::duplex(256);
        let (upstream_outer, mut upstream_inner) = tokio::io::duplex(32);
        const PAYLOAD: usize = 100;
        // Masked client->upstream frame: 2-byte header + 4-byte mask key + payload.
        const EXPECTED: usize = 2 + 4 + PAYLOAD;
        client_outer
            .write_all(&raw_unmasked_text_frame(PAYLOAD))
            .await
            .unwrap();

        let received = Arc::new(AtomicUsize::new(0));
        let received_reader = Arc::clone(&received);
        let reader = tokio::spawn(async move {
            let mut upstream_outer = upstream_outer;
            let mut buf = [0u8; 4];
            let mut count = 0usize;
            while count < EXPECTED {
                match upstream_outer.read(&mut buf).await {
                    Ok(0) | Err(_) => break,
                    Ok(n) => {
                        count += n;
                        received_reader.store(count, Ordering::SeqCst);
                        if count < EXPECTED {
                            sleep(Duration::from_millis(20)).await;
                        }
                    }
                }
            }
        });

        let (tx, _rx) = mpsc::channel::<WsMessageData>(16);
        let mut inject_rx = mpsc::channel::<WsInjectRequest>(WS_INJECT_CHANNEL_CAPACITY).1;

        let result = tokio::time::timeout(
            Duration::from_secs(5),
            relay_websocket_frames(
                &mut client_inner,
                &mut upstream_inner,
                "sess-slow-write",
                &tx,
                &mut inject_rx,
            ),
        )
        .await;

        let reader_finished = tokio::time::timeout(Duration::from_secs(2), reader).await;
        let _ = client_outer;

        assert!(
            result.is_ok(),
            "relay must not hang with a slow but progressing WS peer"
        );
        assert!(
            reader_finished.is_ok(),
            "slow WS reader should finish after the relay exits"
        );
        assert_eq!(
            received.load(Ordering::SeqCst),
            EXPECTED,
            "the complete frame must reach the slow peer; a naive whole-write timeout truncates it"
        );
    }

    // -----------------------------------------------------------------------
    // P0-3: WS capture admission through the shared capture byte budget
    // -----------------------------------------------------------------------

    #[tokio::test]
    async fn relay_with_capture_budget_admits_message_and_receiver_releases_bytes() {
        use crate::capture_budget::{capture_cost_ws_message, CaptureBudget, CaptureReceiver};

        const LIMIT: usize = 1_000_000;
        let budget = Arc::new(CaptureBudget::new(LIMIT));
        let (mut client_outer, mut client_inner) = tokio::io::duplex(256);
        let (mut upstream_outer, mut upstream_inner) = tokio::io::duplex(256);
        client_outer
            .write_all(&raw_unmasked_text_frame(5))
            .await
            .unwrap();
        // Close the client write side so the relay can end after this frame.
        client_outer.shutdown().await.unwrap();

        let (tx, rx) = mpsc::channel::<WsMessageData>(16);
        let mut rx = CaptureReceiver::new(rx, Some(Arc::clone(&budget)), capture_cost_ws_message);
        let mut inject_rx = mpsc::channel::<WsInjectRequest>(WS_INJECT_CHANNEL_CAPACITY).1;

        let budget_for_relay = Arc::clone(&budget);
        let relay_task = tokio::spawn(async move {
            relay_websocket_frames_with_budget(
                &mut client_inner,
                &mut upstream_inner,
                "sess-budget-admit",
                &tx,
                Some(budget_for_relay.as_ref()),
                &mut inject_rx,
            )
            .await;
        });

        // Forwarded masked frame: 2-byte header + 4-byte mask key + 5-byte payload.
        let mut forwarded = [0u8; 11];
        timeout(
            Duration::from_secs(2),
            upstream_outer.read_exact(&mut forwarded),
        )
        .await
        .expect("relay must forward the frame promptly")
        .expect("forwarded frame bytes");
        // Let the relay's upstream read observe EOF and finish.
        upstream_outer.shutdown().await.unwrap();
        timeout(Duration::from_secs(2), relay_task)
            .await
            .expect("relay task must finish")
            .expect("relay task must not panic");

        assert!(
            budget.available_bytes() < LIMIT,
            "capture admission must reserve payload bytes until the receiver takes the message"
        );
        let message = timeout(Duration::from_secs(1), rx.recv())
            .await
            .expect("captured message must be queued")
            .expect("capture receiver still open");
        assert_eq!(message.payload_text.as_deref(), Some("xxxxx"));
        assert_eq!(
            budget.available_bytes(),
            LIMIT,
            "CaptureReceiver::recv must release the message's reserved bytes"
        );
    }

    #[tokio::test]
    async fn relay_with_capture_budget_exhausted_still_forwards_frames() {
        use crate::capture_budget::CaptureBudget;

        // One byte of budget cannot admit any WS message: admission must drop
        // the capture immediately (no WsCaptureSend 2s wait) and forwarding
        // must continue unaffected.
        let budget = Arc::new(CaptureBudget::new(1));
        let (mut client_outer, mut client_inner) = tokio::io::duplex(256);
        let (mut upstream_outer, mut upstream_inner) = tokio::io::duplex(256);
        client_outer
            .write_all(&raw_unmasked_text_frame(5))
            .await
            .unwrap();
        client_outer.shutdown().await.unwrap();

        let (tx, rx) = mpsc::channel::<WsMessageData>(16);
        let mut inject_rx = mpsc::channel::<WsInjectRequest>(WS_INJECT_CHANNEL_CAPACITY).1;

        let started = std::time::Instant::now();
        let budget_for_relay = Arc::clone(&budget);
        let relay_task = tokio::spawn(async move {
            relay_websocket_frames_with_budget(
                &mut client_inner,
                &mut upstream_inner,
                "sess-budget-exhausted",
                &tx,
                Some(budget_for_relay.as_ref()),
                &mut inject_rx,
            )
            .await;
        });

        // The 1s upper bound is deliberately below the default 2s
        // WsCaptureSend wait: budget exhaustion must not wait at all.
        let mut forwarded = [0u8; 11];
        timeout(
            Duration::from_secs(1),
            upstream_outer.read_exact(&mut forwarded),
        )
        .await
        .expect("capture budget exhaustion must not block frame forwarding")
        .expect("forwarded frame bytes");
        upstream_outer.shutdown().await.unwrap();
        timeout(Duration::from_secs(1), relay_task)
            .await
            .expect("relay task must finish")
            .expect("relay task must not panic");
        let elapsed = started.elapsed();

        assert!(
            elapsed < Duration::from_secs(1),
            "budget-exhausted WS capture must drop immediately (not wait WsCaptureSend), took {elapsed:?}"
        );
        assert_eq!(
            rx.len(),
            0,
            "the frame must be dropped before enqueueing when the budget is exhausted"
        );
        assert_eq!(
            budget.available_bytes(),
            1,
            "a rejected admission must not consume any budget"
        );
    }
}
