//! Bounded, per-direction gRPC framing for an active HTTP body. This path
//! never decompresses data or tries to resolve a schema on the proxy thread.

use std::fmt;

use serde::Serialize;

use crate::framing::{
    FrameKind, FramingKind, GrpcFrameHeader, GrpcWebTextDecoder, GRPC_HEADER_BYTES,
};
use crate::limits::MAX_FRAME_BYTES;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum LiveGrpcIssue {
    HttpEncoding,
    InvalidBase64,
    InvalidFrame,
    TruncatedFrame,
    FrameTooLarge,
}

pub struct LiveGrpcFrame {
    pub index: usize,
    pub kind: FrameKind,
    /// Offset of the frame header in the binary (Base64-decoded) stream.
    pub offset: u64,
    pub length: usize,
    pub compressed: bool,
    /// Original wire payload, excluding the header. Invalid or oversized
    /// frames retain their position but do not retain their bytes.
    pub payload: Option<Vec<u8>>,
}

impl fmt::Debug for LiveGrpcFrame {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("LiveGrpcFrame")
            .field("index", &self.index)
            .field("kind", &self.kind)
            .field("offset", &self.offset)
            .field("length", &self.length)
            .field("compressed", &self.compressed)
            .finish_non_exhaustive()
    }
}

pub struct LiveGrpcFramer {
    text: Option<GrpcWebTextDecoder>,
    binary: BinaryFramer,
    error: Option<LiveGrpcIssue>,
    finished: bool,
}

impl fmt::Debug for LiveGrpcFramer {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("LiveGrpcFramer")
            .field("kind", &self.binary.kind)
            .field("frames", &self.binary.index)
            .field("error", &self.error)
            .finish_non_exhaustive()
    }
}

impl LiveGrpcFramer {
    pub fn new(kind: FramingKind, payload_limit: usize) -> Self {
        Self {
            text: (kind == FramingKind::GrpcWebText).then(GrpcWebTextDecoder::default),
            binary: BinaryFramer {
                kind,
                payload_limit: payload_limit.min(MAX_FRAME_BYTES),
                header: [0; GRPC_HEADER_BYTES],
                header_used: 0,
                pending: None,
                index: 0,
                offset: 0,
                after_trailer: false,
            },
            error: (kind == FramingKind::RawProtobuf).then_some(LiveGrpcIssue::InvalidFrame),
            finished: false,
        }
    }

    /// A terminal transport error. Recoverable frame issues accompany their
    /// completed frames in the callback, so later frames can still be shown.
    pub fn issue(&self) -> Option<LiveGrpcIssue> {
        self.error
    }

    pub fn push(
        &mut self,
        bytes: &[u8],
        mut emit: impl FnMut(LiveGrpcFrame, Option<LiveGrpcIssue>),
    ) {
        if self.finished || self.error.is_some() {
            return;
        }
        if let Some(text) = &mut self.text {
            if text
                .push(bytes, |b| self.binary.push(b, &mut emit))
                .is_err()
            {
                self.error = Some(LiveGrpcIssue::InvalidBase64);
                self.binary.pending = None;
            }
        } else {
            self.binary.push(bytes, &mut emit);
        }
    }

    /// Flush an unpadded gRPC-Web text tail only at EOF. Never submit a
    /// partial envelope as a complete frame.
    pub fn finish(
        &mut self,
        mut emit: impl FnMut(LiveGrpcFrame, Option<LiveGrpcIssue>),
    ) -> Option<LiveGrpcIssue> {
        if self.finished || self.error.is_some() {
            return self.error;
        }
        self.finished = true;
        if let Some(text) = &mut self.text
            && let Err(error) = text.finish(|b| self.binary.push(b, &mut emit))
        {
            self.error = Some(match error.code {
                crate::ProtobufErrorCode::TruncatedFrame => LiveGrpcIssue::TruncatedFrame,
                _ => LiveGrpcIssue::InvalidBase64,
            });
        }
        if self.binary.pending.take().is_some() || self.binary.header_used != 0 {
            self.error.get_or_insert(LiveGrpcIssue::TruncatedFrame);
        }
        self.error
    }
}

struct BinaryFramer {
    kind: FramingKind,
    payload_limit: usize,
    header: [u8; GRPC_HEADER_BYTES],
    header_used: usize,
    pending: Option<PendingFrame>,
    index: usize,
    offset: u64,
    after_trailer: bool,
}

struct PendingFrame {
    header: GrpcFrameHeader,
    remaining: usize,
    issue: Option<LiveGrpcIssue>,
    payload: Option<Vec<u8>>,
}

impl BinaryFramer {
    fn push(
        &mut self,
        mut bytes: &[u8],
        emit: &mut impl FnMut(LiveGrpcFrame, Option<LiveGrpcIssue>),
    ) {
        while !bytes.is_empty() {
            if self.header_used < GRPC_HEADER_BYTES {
                let count = (GRPC_HEADER_BYTES - self.header_used).min(bytes.len());
                self.header[self.header_used..self.header_used + count]
                    .copy_from_slice(&bytes[..count]);
                self.header_used += count;
                bytes = &bytes[count..];
                if self.header_used < GRPC_HEADER_BYTES {
                    return;
                }
            }

            let pending = self.pending.get_or_insert_with(|| {
                let header = GrpcFrameHeader::parse(self.kind, self.header);
                let issue = if self.after_trailer || !header.valid_flags {
                    Some(LiveGrpcIssue::InvalidFrame)
                } else if header.length > self.payload_limit {
                    Some(LiveGrpcIssue::FrameTooLarge)
                } else {
                    None
                };
                PendingFrame {
                    remaining: header.length,
                    header,
                    issue,
                    // Grow only with received data, never the declared length.
                    payload: issue.is_none().then(Vec::new),
                }
            });
            let count = pending.remaining.min(bytes.len());
            if let Some(payload) = &mut pending.payload {
                payload.extend_from_slice(&bytes[..count]);
            }
            bytes = &bytes[count..];
            pending.remaining -= count;
            if pending.remaining != 0 {
                return;
            }

            let frame = LiveGrpcFrame {
                index: self.index,
                kind: pending.header.kind,
                offset: self.offset,
                length: pending.header.length,
                compressed: pending.header.compressed,
                payload: pending.payload.take(),
            };
            self.after_trailer |= frame.kind == FrameKind::Trailer;
            self.index = self.index.saturating_add(1);
            self.offset = self
                .offset
                .saturating_add(GRPC_HEADER_BYTES as u64 + frame.length as u64);
            emit(frame, pending.issue);
            self.header_used = 0;
            self.pending = None;
        }
    }
}

#[cfg(test)]
mod tests {
    use base64::{engine::general_purpose::STANDARD, Engine};

    use super::*;

    fn envelope(flags: u8, payload: &[u8]) -> Vec<u8> {
        let mut encoded = vec![flags];
        encoded.extend_from_slice(&(payload.len() as u32).to_be_bytes());
        encoded.extend_from_slice(payload);
        encoded
    }

    #[test]
    fn emits_each_complete_frame_immediately_across_any_http_split() {
        let first = envelope(1, b"abc");
        let stream = [first.clone(), envelope(0, b"")].concat();
        for split in 0..=stream.len() {
            let mut framer = LiveGrpcFramer::new(FramingKind::Grpc, 3);
            let mut frames = Vec::new();

            framer.push(&stream[..split], |frame, issue| frames.push((frame, issue)));
            assert_eq!(
                frames.len(),
                usize::from(split >= first.len()) + usize::from(split == stream.len())
            );
            framer.push(&stream[split..], |frame, issue| frames.push((frame, issue)));

            assert_eq!(frames.len(), 2);
            assert!(frames.iter().all(|(_, issue)| issue.is_none()));
            assert_eq!(frames[0].0.payload.as_deref(), Some(&b"abc"[..]));
            assert!(frames[0].0.compressed);
            assert_eq!(frames[1].0.index, 1);
            assert_eq!(frames[1].0.offset, first.len() as u64);
            assert_eq!(frames[1].0.payload.as_deref(), Some(&[][..]));
            assert_eq!(framer.finish(|_, _| panic!("unexpected frame")), None);
        }
    }

    #[test]
    fn skips_oversized_payload_and_keeps_the_next_frame_aligned() {
        let mut framer = LiveGrpcFramer::new(FramingKind::Grpc, 2);
        let mut frames = Vec::new();
        let stream = [envelope(0, b"abcd"), envelope(0, b"ok")].concat();

        for chunk in stream.chunks(2) {
            framer.push(chunk, |frame, issue| frames.push((frame, issue)));
        }

        assert_eq!(frames.len(), 2);
        assert_eq!(frames[0].1, Some(LiveGrpcIssue::FrameTooLarge));
        assert!(frames[0].0.payload.is_none());
        assert_eq!(frames[1].0.offset, 9);
        assert_eq!(frames[1].0.payload.as_deref(), Some(&b"ok"[..]));
    }

    #[test]
    fn truncated_maximum_length_frame_keeps_no_payload() {
        let mut framer = LiveGrpcFramer::new(FramingKind::Grpc, usize::MAX);

        framer.push(&[0, 255, 255, 255, 255, 1], |_, _| panic!("partial frame"));

        assert!(framer.binary.pending.as_ref().unwrap().payload.is_none());
        assert_eq!(
            framer.finish(|_, _| panic!("partial frame")),
            Some(LiveGrpcIssue::TruncatedFrame)
        );
    }

    #[test]
    fn web_text_decodes_independent_flushes_and_split_quanta() {
        let first = envelope(0, b"ab");
        let bytes = [first.clone(), envelope(0x81, b"xyz")].concat();
        let text = bytes
            .chunks(4)
            .map(|chunk| STANDARD.encode(chunk))
            .collect::<Vec<_>>()
            .join(" \r\n");
        let mut framer = LiveGrpcFramer::new(FramingKind::GrpcWebText, 16);
        let mut frames = Vec::new();

        for chunk in text.as_bytes().chunks(1) {
            framer.push(chunk, |frame, issue| frames.push((frame, issue)));
        }

        assert_eq!(frames.len(), 2);
        assert!(frames.iter().all(|(_, issue)| issue.is_none()));
        assert_eq!(frames[0].0.payload.as_deref(), Some(&b"ab"[..]));
        assert_eq!(frames[1].0.offset, first.len() as u64);
        assert_eq!(frames[1].0.kind, FrameKind::Trailer);
        assert!(frames[1].0.compressed);
        assert_eq!(frames[1].0.payload.as_deref(), Some(&b"xyz"[..]));
    }

    #[test]
    fn only_eof_flushes_an_unpadded_base64_tail() {
        let mut framer = LiveGrpcFramer::new(FramingKind::GrpcWebText, 16);
        let text = STANDARD.encode(envelope(0, b"ab"));
        let mut frames = Vec::new();

        framer.push(text.trim_end_matches('=').as_bytes(), |_, _| {
            panic!("early")
        });
        let error = framer.finish(|frame, issue| frames.push((frame, issue)));

        assert_eq!(error, None);
        assert_eq!(frames.len(), 1);
        assert_eq!(frames[0].0.payload.as_deref(), Some(&b"ab"[..]));
        assert_eq!(framer.finish(|_, _| panic!("duplicate frame")), None);
    }

    #[test]
    fn malformed_base64_stops_decoding_without_guessing_a_new_boundary() {
        let mut framer = LiveGrpcFramer::new(FramingKind::GrpcWebText, 16);
        let text = STANDARD.encode(envelope(0, b"abc"));

        framer.push(b"AAA!", |_, _| panic!("invalid frame"));
        framer.push(text.as_bytes(), |_, _| panic!("resumed malformed stream"));

        assert_eq!(framer.issue(), Some(LiveGrpcIssue::InvalidBase64));
    }

    #[test]
    fn rejects_grpc_web_trailer_flag_on_native_grpc() {
        let mut framer = LiveGrpcFramer::new(FramingKind::Grpc, 16);
        let mut frames = Vec::new();

        framer.push(&envelope(0x80, b""), |frame, issue| {
            frames.push((frame, issue))
        });

        assert_eq!(frames[0].1, Some(LiveGrpcIssue::InvalidFrame));
        assert!(frames[0].0.payload.is_none());
    }

    #[test]
    fn does_not_expose_payload_after_web_trailer() {
        let mut framer = LiveGrpcFramer::new(FramingKind::GrpcWebBinary, 32);
        let mut frames = Vec::new();

        framer.push(&envelope(0x80, b"grpc-status: 0\r\n"), |frame, issue| {
            frames.push((frame, issue));
        });
        framer.push(&envelope(0, b"extra"), |frame, issue| {
            frames.push((frame, issue))
        });

        assert_eq!(frames[0].0.kind, FrameKind::Trailer);
        assert_eq!(frames[1].1, Some(LiveGrpcIssue::InvalidFrame));
        assert!(frames[1].0.payload.is_none());
    }
}
