//! Local, interactive gRPC client used by the desktop request workbench.
//!
//! The transport is direct (like Compose), does not traverse the capture proxy,
//! and never persists message payloads. Calls are bounded by explicit size,
//! concurrency and idle limits; the caller can keep client-streaming and
//! bidirectional streams open and half-close them from another command.

use std::{
    collections::HashMap,
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

use aiproxy_protobuf::{
    decode_grpc_json_message, encode_grpc_json_message, DecodeLimits, ParsedDescriptorSet,
    ProtobufError, MAX_FRAME_BYTES,
};
use base64::{engine::general_purpose::STANDARD, Engine as _};
use bytes::{Buf, BufMut};
use futures_util::{stream, FutureExt};
use http::{uri::PathAndQuery, HeaderMap};
use serde::Serialize;
use serde_json::Value;
use tokio::sync::{mpsc, oneshot};
use tonic::{
    codec::{Codec, DecodeBuf, Decoder, EncodeBuf, Encoder},
    metadata::{Ascii, Binary, MetadataKey, MetadataMap, MetadataValue},
    transport::{ClientTlsConfig, Endpoint},
    Request, Status, Streaming,
};
use url::Url;

pub const MAX_CONCURRENT_GRPC_CLIENT_CALLS: usize = 16;
const MESSAGE_QUEUE_CAPACITY: usize = 32;

type EventCallback = Arc<dyn Fn(GrpcClientEvent) + Send + Sync>;

#[derive(Clone)]
pub struct GrpcClientStartConfig {
    pub call_id: String,
    /// Endpoint origin only, for example `https://127.0.0.1:50051`.
    pub url: String,
    /// Fully-qualified RPC path, for example `/package.Service/Method`.
    pub method_path: String,
    pub descriptors: Arc<ParsedDescriptorSet>,
    pub metadata: Vec<(String, String)>,
    /// Required for non-client-streaming RPCs; optional for client-streaming
    /// and bidirectional RPCs.
    pub initial_message_json: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct GrpcClientStarted {
    pub call_id: String,
    pub service: String,
    pub method: String,
    pub path: String,
    pub input_type: String,
    pub output_type: String,
    pub client_streaming: bool,
    pub server_streaming: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct GrpcMetadataEntry {
    pub name: String,
    pub value: String,
}

const MAX_GRPC_METADATA_ENTRIES: usize = 256;

#[derive(Debug, Clone, Serialize)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum GrpcClientEventKind {
    ResponseHeaders {
        headers: Vec<GrpcMetadataEntry>,
        #[serde(skip_serializing_if = "std::ops::Not::not")]
        metadata_truncated: bool,
    },
    RequestMessage {
        index: u64,
        size_bytes: usize,
        message: Value,
    },
    ResponseMessage {
        index: u64,
        size_bytes: usize,
        #[serde(skip_serializing_if = "Option::is_none")]
        message: Option<Value>,
        #[serde(skip_serializing_if = "Option::is_none")]
        decode_error: Option<String>,
        #[serde(skip_serializing_if = "Option::is_none")]
        decode_error_message: Option<String>,
    },
    Finished {
        ok: bool,
        #[serde(skip_serializing_if = "Option::is_none")]
        status_code: Option<i32>,
        #[serde(skip_serializing_if = "Option::is_none")]
        status_name: Option<String>,
        #[serde(skip_serializing_if = "Option::is_none")]
        status_message: Option<String>,
        #[serde(skip_serializing_if = "Option::is_none")]
        error_code: Option<String>,
        trailers: Vec<GrpcMetadataEntry>,
        #[serde(skip_serializing_if = "std::ops::Not::not")]
        metadata_truncated: bool,
        duration_ms: u64,
    },
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct GrpcClientEvent {
    pub call_id: String,
    pub sequence: u64,
    pub elapsed_ms: u64,
    #[serde(flatten)]
    pub event: GrpcClientEventKind,
}

#[derive(Debug, Clone, thiserror::Error)]
pub enum GrpcClientError {
    #[error("{0}")]
    InvalidInput(String),
    #[error("{0}")]
    Protobuf(#[from] ProtobufError),
    #[error("The gRPC call is no longer active.")]
    CallNotFound,
    #[error("This gRPC method is not client-streaming or is already half-closed.")]
    CallNotOpen,
    #[error("The maximum number of concurrent gRPC calls is already active.")]
    TooManyCalls,
}

impl GrpcClientError {
    pub fn code(&self) -> &'static str {
        match self {
            Self::InvalidInput(_) => "INVALID_INPUT",
            Self::Protobuf(error) => error.code.as_str(),
            Self::CallNotFound => "GRPC_CALL_NOT_FOUND",
            Self::CallNotOpen => "GRPC_CALL_NOT_OPEN",
            Self::TooManyCalls => "TOO_MANY_GRPC_CALLS",
        }
    }
}

#[derive(Debug, Clone, Copy)]
struct RawBytesCodec;

#[derive(Debug, Clone, Copy, Default)]
struct RawBytesEncoder;

#[derive(Debug, Clone, Copy, Default)]
struct RawBytesDecoder;

impl Codec for RawBytesCodec {
    type Encode = Vec<u8>;
    type Decode = Vec<u8>;
    type Encoder = RawBytesEncoder;
    type Decoder = RawBytesDecoder;

    fn encoder(&mut self) -> Self::Encoder {
        RawBytesEncoder
    }

    fn decoder(&mut self) -> Self::Decoder {
        RawBytesDecoder
    }
}

impl Encoder for RawBytesEncoder {
    type Item = Vec<u8>;
    type Error = Status;

    fn encode(&mut self, item: Self::Item, dst: &mut EncodeBuf<'_>) -> Result<(), Self::Error> {
        dst.put_slice(&item);
        Ok(())
    }
}

impl Decoder for RawBytesDecoder {
    type Item = Vec<u8>;
    type Error = Status;

    fn decode(&mut self, src: &mut DecodeBuf<'_>) -> Result<Option<Self::Item>, Self::Error> {
        let bytes = src.copy_to_bytes(src.remaining());
        Ok(Some(bytes.to_vec()))
    }
}

struct EventInner {
    call_id: String,
    started: Instant,
    sequence: u64,
    request_index: u64,
    finished: bool,
    callback: EventCallback,
}

struct EventSink {
    inner: Mutex<EventInner>,
}

impl EventSink {
    fn new(call_id: String, callback: EventCallback) -> Self {
        Self {
            inner: Mutex::new(EventInner {
                call_id,
                started: Instant::now(),
                sequence: 0,
                request_index: 0,
                finished: false,
                callback,
            }),
        }
    }

    fn elapsed_ms(&self) -> u64 {
        self.inner
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .started
            .elapsed()
            .as_millis() as u64
    }

    fn emit(&self, event: GrpcClientEventKind) -> bool {
        let mut inner = self.inner.lock().unwrap_or_else(|error| error.into_inner());
        if inner.finished {
            return false;
        }
        inner.sequence = inner.sequence.saturating_add(1);
        let sequence = inner.sequence;
        let elapsed_ms = inner.started.elapsed().as_millis() as u64;
        let call_id = inner.call_id.clone();
        let callback = Arc::clone(&inner.callback);
        // Invoke under the lock so a concurrent cancel cannot emit its final
        // event before an earlier message event reaches the frontend.
        callback(GrpcClientEvent {
            call_id,
            sequence,
            elapsed_ms,
            event,
        });
        true
    }

    fn emit_request(&self, size_bytes: usize, message: Value) -> bool {
        let mut inner = self.inner.lock().unwrap_or_else(|error| error.into_inner());
        if inner.finished {
            return false;
        }
        let index = inner.request_index;
        inner.request_index = inner.request_index.saturating_add(1);
        inner.sequence = inner.sequence.saturating_add(1);
        let sequence = inner.sequence;
        let elapsed_ms = inner.started.elapsed().as_millis() as u64;
        let call_id = inner.call_id.clone();
        let callback = Arc::clone(&inner.callback);
        callback(GrpcClientEvent {
            call_id,
            sequence,
            elapsed_ms,
            event: GrpcClientEventKind::RequestMessage {
                index,
                size_bytes,
                message,
            },
        });
        true
    }

    fn finish(&self, event: GrpcClientEventKind) -> bool {
        let mut inner = self.inner.lock().unwrap_or_else(|error| error.into_inner());
        if inner.finished {
            return false;
        }
        inner.finished = true;
        inner.sequence = inner.sequence.saturating_add(1);
        let sequence = inner.sequence;
        let elapsed_ms = inner.started.elapsed().as_millis() as u64;
        let call_id = inner.call_id.clone();
        let callback = Arc::clone(&inner.callback);
        callback(GrpcClientEvent {
            call_id,
            sequence,
            elapsed_ms,
            event,
        });
        true
    }
}

struct ActiveCall {
    sender: Option<mpsc::Sender<Vec<u8>>>,
    abort: tokio::task::AbortHandle,
    sink: Arc<EventSink>,
    descriptors: Arc<ParsedDescriptorSet>,
    input_type: String,
}

enum CallEntry {
    Preparing { cancelled: bool },
    Active(ActiveCall),
}

#[derive(Default)]
struct Registry {
    calls: HashMap<String, CallEntry>,
}

/// Owns a bounded slot while the desktop loads and parses the descriptor.
/// Dropping it on any error releases the id without starting a transport.
pub struct GrpcClientReservation {
    inner: Arc<Mutex<Registry>>,
    call_id: String,
    promoted: bool,
}

impl Drop for GrpcClientReservation {
    fn drop(&mut self) {
        if !self.promoted {
            lock_registry(&self.inner).calls.remove(&self.call_id);
        }
    }
}

/// Thread-safe registry of interactive gRPC calls. It is owned by the desktop
/// app and is not exposed through MCP or the capture database.
#[derive(Clone, Default)]
pub struct GrpcClientManager {
    inner: Arc<Mutex<Registry>>,
}

impl std::fmt::Debug for GrpcClientManager {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let active = self
            .inner
            .lock()
            .map(|registry| registry.calls.len())
            .unwrap_or_default();
        f.debug_struct("GrpcClientManager")
            .field("active_calls", &active)
            .finish()
    }
}

impl GrpcClientManager {
    pub fn start(
        &self,
        config: GrpcClientStartConfig,
        callback: impl Fn(GrpcClientEvent) + Send + Sync + 'static,
    ) -> Result<GrpcClientStarted, GrpcClientError> {
        self.reserve(&config.call_id)?.start(config, callback)
    }

    pub fn reserve(&self, call_id: &str) -> Result<GrpcClientReservation, GrpcClientError> {
        let call_id = call_id.trim();
        if call_id.is_empty() || call_id.len() > 128 || call_id.chars().any(char::is_control) {
            return Err(GrpcClientError::InvalidInput(
                "callId must be a non-empty printable string of at most 128 characters.".into(),
            ));
        }
        let mut registry = lock_registry(&self.inner);
        if registry.calls.contains_key(call_id) {
            return Err(GrpcClientError::InvalidInput(
                "A gRPC call with this callId is already active.".into(),
            ));
        }
        if registry.calls.len() >= MAX_CONCURRENT_GRPC_CLIENT_CALLS {
            return Err(GrpcClientError::TooManyCalls);
        }
        registry.calls.insert(
            call_id.to_string(),
            CallEntry::Preparing { cancelled: false },
        );
        Ok(GrpcClientReservation {
            inner: Arc::clone(&self.inner),
            call_id: call_id.to_string(),
            promoted: false,
        })
    }
}

impl GrpcClientReservation {
    pub fn ensure_pending(&self) -> Result<(), GrpcClientError> {
        match lock_registry(&self.inner).calls.get(&self.call_id) {
            Some(CallEntry::Preparing { cancelled: false }) => Ok(()),
            _ => Err(GrpcClientError::CallNotFound),
        }
    }

    pub fn start(
        mut self,
        config: GrpcClientStartConfig,
        callback: impl Fn(GrpcClientEvent) + Send + Sync + 'static,
    ) -> Result<GrpcClientStarted, GrpcClientError> {
        self.ensure_pending()?;
        let call_id = config.call_id.trim().to_string();
        if self.call_id != call_id {
            return Err(GrpcClientError::InvalidInput(
                "The callId does not match the reserved gRPC call.".into(),
            ));
        }
        let endpoint_url = normalize_endpoint_url(&config.url)?;
        let method = config
            .descriptors
            .method_for_path(&config.method_path)
            .ok_or_else(|| {
                GrpcClientError::InvalidInput(
                    "The selected descriptor set does not define this RPC method.".into(),
                )
            })?;
        let method_path = format!("/{}/{}", method.service, method.method);
        if !method.client_streaming && config.initial_message_json.is_none() {
            return Err(GrpcClientError::InvalidInput(
                "This RPC requires an initial JSON message before it can start.".into(),
            ));
        }
        let headers = build_request_headers(&config.metadata)?;
        let initial = match config.initial_message_json.as_deref() {
            Some(json) => {
                let bytes =
                    encode_grpc_json_message(&config.descriptors, &method.input_type, json)?;
                let message: Value = serde_json::from_str(json).map_err(|error| {
                    GrpcClientError::InvalidInput(format!("Invalid gRPC JSON message: {error}"))
                })?;
                Some((bytes, message))
            }
            None => None,
        };
        let (sender, receiver) = mpsc::channel::<Vec<u8>>(MESSAGE_QUEUE_CAPACITY);
        if let Some((bytes, _)) = &initial {
            sender.try_send(bytes.clone()).map_err(|_| {
                GrpcClientError::InvalidInput("Unable to queue the initial message.".into())
            })?;
        }
        let sink = Arc::new(EventSink::new(call_id.clone(), Arc::new(callback)));
        let descriptors = Arc::clone(&config.descriptors);
        let started = GrpcClientStarted {
            call_id: call_id.clone(),
            service: method.service.clone(),
            method: method.method.clone(),
            path: method_path.clone(),
            input_type: method.input_type.clone(),
            output_type: method.output_type.clone(),
            client_streaming: method.client_streaming,
            server_streaming: method.server_streaming,
        };
        let (launch_tx, launch_rx) = oneshot::channel::<()>();
        let driver = Driver {
            call_id: call_id.clone(),
            endpoint_url,
            method_path,
            output_type: method.output_type,
            descriptors,
            headers,
            sink: Arc::clone(&sink),
            registry: Arc::clone(&self.inner),
        };
        {
            let mut registry = lock_registry(&self.inner);
            let Some(slot) = registry.calls.get_mut(&call_id) else {
                return Err(GrpcClientError::CallNotFound);
            };
            // Cancel may have raced JSON encoding. Promote under the same
            // lock, so a visible active call always has its abort handle.
            if !matches!(slot, CallEntry::Preparing { cancelled: false }) {
                return Err(GrpcClientError::CallNotFound);
            }
            let task = tokio::spawn(async move {
                if launch_rx.await.is_ok() {
                    driver.run(receiver).await;
                }
            });
            *slot = CallEntry::Active(ActiveCall {
                sender: method.client_streaming.then_some(sender),
                abort: task.abort_handle(),
                sink: Arc::clone(&sink),
                descriptors: config.descriptors,
                input_type: method.input_type,
            });
            self.promoted = true;
        }
        if let Some((bytes, message)) = initial {
            sink.emit_request(bytes.len(), message);
        }
        // Cancellation between registration and the initial request event
        // must not release a stale driver, even when the id has been reused.
        let mut registry = lock_registry(&self.inner);
        if let Some(CallEntry::Active(call)) = registry.calls.get(&call_id)
            && Arc::ptr_eq(&call.sink, &sink)
            && launch_tx.send(()).is_err()
        {
            registry.calls.remove(&call_id);
            return Err(GrpcClientError::CallNotFound);
        }
        Ok(started)
    }
}

impl GrpcClientManager {
    pub async fn send_message(&self, call_id: &str, json: &str) -> Result<(), GrpcClientError> {
        let (sender, descriptors, input_type, sink) = {
            let registry = lock_registry(&self.inner);
            let Some(CallEntry::Active(call)) = registry.calls.get(call_id) else {
                return Err(GrpcClientError::CallNotFound);
            };
            let sender = call.sender.clone().ok_or(GrpcClientError::CallNotOpen)?;
            (
                sender,
                Arc::clone(&call.descriptors),
                call.input_type.clone(),
                Arc::clone(&call.sink),
            )
        };
        let json = json.to_string();
        let (bytes, message) = tokio::task::spawn_blocking(move || {
            let bytes = encode_grpc_json_message(&descriptors, &input_type, &json)?;
            let message: Value = serde_json::from_str(&json).map_err(|error| {
                GrpcClientError::InvalidInput(format!("Invalid gRPC JSON message: {error}"))
            })?;
            Ok::<_, GrpcClientError>((bytes, message))
        })
        .await
        .map_err(|_| {
            GrpcClientError::InvalidInput("The gRPC message encoding task failed.".into())
        })??;
        let size_bytes = bytes.len();
        let permit = sender
            .reserve()
            .await
            .map_err(|_| GrpcClientError::CallNotFound)?;
        // Publish the request event before the frame becomes visible to the
        // transport, so an immediately responding server cannot emit a
        // response event with a lower sequence than its request.
        if !sink.emit_request(size_bytes, message) {
            drop(permit);
            return Err(GrpcClientError::CallNotFound);
        }
        permit.send(bytes);
        Ok(())
    }

    /// End the client half of a client-streaming or bidirectional RPC. The
    /// server may still keep sending messages and terminate the call.
    pub fn half_close(&self, call_id: &str) -> Result<bool, GrpcClientError> {
        let mut registry = lock_registry(&self.inner);
        let Some(CallEntry::Active(call)) = registry.calls.get_mut(call_id) else {
            return Err(GrpcClientError::CallNotFound);
        };
        Ok(call.sender.take().is_some())
    }

    /// Cancel a preparing or active call. An already cancelled or finished
    /// call returns false.
    pub fn cancel(&self, call_id: &str) -> bool {
        let call = {
            let mut registry = lock_registry(&self.inner);
            if let Some(CallEntry::Preparing { cancelled }) = registry.calls.get_mut(call_id) {
                // A blocking parser cannot be aborted. Count it until its
                // owner exits so repeated cancellation cannot bypass the cap.
                return !std::mem::replace(cancelled, true);
            }
            match registry.calls.remove(call_id) {
                Some(CallEntry::Active(call)) => call,
                _ => return false,
            }
        };
        call.abort.abort();
        drop(call.sender);
        call.sink.finish(GrpcClientEventKind::Finished {
            ok: false,
            status_code: Some(1),
            status_name: Some("CANCELLED".into()),
            status_message: Some("The call was cancelled.".into()),
            error_code: None,
            trailers: Vec::new(),
            metadata_truncated: false,
            duration_ms: call.sink.elapsed_ms(),
        })
    }

    #[cfg(test)]
    fn active_count(&self) -> usize {
        lock_registry(&self.inner).calls.len()
    }
}

fn lock_registry(inner: &Arc<Mutex<Registry>>) -> std::sync::MutexGuard<'_, Registry> {
    inner.lock().unwrap_or_else(|error| error.into_inner())
}

struct Driver {
    call_id: String,
    endpoint_url: String,
    method_path: String,
    output_type: String,
    descriptors: Arc<ParsedDescriptorSet>,
    headers: MetadataMap,
    sink: Arc<EventSink>,
    registry: Arc<Mutex<Registry>>,
}

impl Drop for Driver {
    fn drop(&mut self) {
        // A cancelled driver can outlive a new call using the same id.
        let mut registry = lock_registry(&self.registry);
        if let Some(CallEntry::Active(call)) = registry.calls.get(&self.call_id)
            && Arc::ptr_eq(&call.sink, &self.sink)
        {
            registry.calls.remove(&self.call_id);
        }
    }
}

impl Driver {
    async fn run(self, receiver: mpsc::Receiver<Vec<u8>>) {
        // A transport decoder can unwind on malformed peer metadata. Discard
        // the entire RPC in that case, never poll the failed stream again.
        if std::panic::AssertUnwindSafe(self.run_inner(receiver))
            .catch_unwind()
            .await
            .is_err()
        {
            tracing::error!(
                event = "grpc_client_driver_failed",
                "gRPC driver terminated unexpectedly"
            );
            self.finish_transport_error(
                "GRPC_CLIENT_DRIVER_FAILED",
                "The gRPC transport terminated unexpectedly.".into(),
            );
        }
    }

    async fn run_inner(&self, receiver: mpsc::Receiver<Vec<u8>>) {
        aiproxy_tls_manager::client::ensure_ring_crypto_provider_installed();
        let mut endpoint = match Endpoint::from_shared(self.endpoint_url.clone()) {
            Ok(endpoint) => endpoint
                .connect_timeout(crate::timeout_for(crate::TimeoutKind::ConnectTunnelConnect))
                .http2_keep_alive_interval(Duration::from_secs(30))
                .keep_alive_timeout(Duration::from_secs(20))
                .keep_alive_while_idle(true),
            Err(error) => {
                self.finish_transport_error("GRPC_CLIENT_INVALID_ENDPOINT", error.to_string());
                return;
            }
        };
        if self.endpoint_url.starts_with("https://") {
            let tls = ClientTlsConfig::new()
                .with_native_roots()
                .with_webpki_roots();
            endpoint = match endpoint.tls_config(tls) {
                Ok(configured) => configured,
                Err(error) => {
                    self.finish_transport_error("GRPC_CLIENT_TLS_ERROR", error.to_string());
                    return;
                }
            };
        }
        let channel = match endpoint.connect().await {
            Ok(channel) => channel,
            Err(error) => {
                self.finish_transport_error("GRPC_CLIENT_CONNECT_FAILED", error.to_string());
                return;
            }
        };
        let mut grpc = tonic::client::Grpc::new(channel);
        grpc = grpc
            .accept_compressed(tonic::codec::CompressionEncoding::Gzip)
            .max_decoding_message_size(MAX_FRAME_BYTES)
            .max_encoding_message_size(MAX_FRAME_BYTES);
        if let Err(error) = grpc.ready().await {
            self.finish_transport_error("GRPC_CLIENT_CONNECT_FAILED", error.to_string());
            return;
        }
        let path: PathAndQuery = match self.method_path.parse() {
            Ok(path) => path,
            Err(_) => {
                self.finish_transport_error(
                    "GRPC_CLIENT_INVALID_ENDPOINT",
                    "The RPC path is invalid.".into(),
                );
                return;
            }
        };
        let request_stream = stream::unfold(receiver, |mut receiver| async move {
            receiver.recv().await.map(|message| (message, receiver))
        });
        let mut request = Request::new(request_stream);
        *request.metadata_mut() = self.headers.clone();

        let response = match tokio::time::timeout(
            crate::timeout_for(crate::TimeoutKind::UpstreamRequest),
            grpc.streaming(request, path, RawBytesCodec),
        )
        .await
        {
            Ok(Ok(response)) => response,
            Ok(Err(status)) => {
                self.finish_status(status);
                return;
            }
            Err(_) => {
                self.finish_transport_error(
                    "GRPC_CLIENT_TIMEOUT",
                    "The server did not return gRPC response headers in time.".into(),
                );
                return;
            }
        };
        let headers = response.metadata().clone().into_headers();
        if !is_grpc_content_type(&headers) {
            self.finish_transport_error(
                "GRPC_CLIENT_INVALID_CONTENT_TYPE",
                "The server did not return an application/grpc response.".into(),
            );
            return;
        }
        let (headers, metadata_truncated) = headers_to_entries(&headers);
        self.sink.emit(GrpcClientEventKind::ResponseHeaders {
            headers,
            metadata_truncated,
        });
        self.read_responses(response.into_inner()).await;
    }

    async fn read_responses(&self, mut response: Streaming<Vec<u8>>) {
        let mut index = 0u64;
        loop {
            let next = tokio::time::timeout(
                crate::timeout_for(crate::TimeoutKind::GrpcIdle),
                response.message(),
            )
            .await;
            match next {
                Ok(Ok(Some(bytes))) => {
                    let size_bytes = bytes.len();
                    match decode_grpc_json_message(
                        &self.descriptors,
                        &self.output_type,
                        &bytes,
                        &DecodeLimits::default(),
                    ) {
                        Ok(message) => {
                            self.sink.emit(GrpcClientEventKind::ResponseMessage {
                                index,
                                size_bytes,
                                message: Some(message),
                                decode_error: None,
                                decode_error_message: None,
                            });
                        }
                        Err(error) => {
                            self.sink.emit(GrpcClientEventKind::ResponseMessage {
                                index,
                                size_bytes,
                                message: None,
                                decode_error: Some(error.code.as_str().to_string()),
                                decode_error_message: Some(error.message),
                            });
                        }
                    }
                    index += 1;
                }
                Ok(Ok(None)) => {
                    match response.trailers().await {
                        Ok(trailers) => {
                            let trailers = trailers
                                .map(|metadata| metadata.into_headers())
                                .unwrap_or_default();
                            let (trailers, metadata_truncated) = headers_to_entries(&trailers);
                            self.sink.finish(GrpcClientEventKind::Finished {
                                ok: true,
                                status_code: Some(0),
                                status_name: Some("OK".into()),
                                status_message: None,
                                error_code: None,
                                trailers,
                                metadata_truncated,
                                duration_ms: self.sink.elapsed_ms(),
                            });
                        }
                        Err(status) => self.finish_status(status),
                    }
                    return;
                }
                Ok(Err(status)) => {
                    self.finish_status(status);
                    return;
                }
                Err(_) => {
                    self.finish_transport_error(
                        "GRPC_CLIENT_IDLE_TIMEOUT",
                        "The gRPC response stream was idle for too long.".into(),
                    );
                    return;
                }
            }
        }
    }

    fn finish_transport_error(&self, code: &str, message: String) {
        self.sink.finish(GrpcClientEventKind::Finished {
            ok: false,
            status_code: None,
            status_name: None,
            status_message: Some(message),
            error_code: Some(code.into()),
            trailers: Vec::new(),
            metadata_truncated: false,
            duration_ms: self.sink.elapsed_ms(),
        });
    }

    fn finish_status(&self, status: Status) {
        let code = status.code() as i32;
        let headers = status.metadata().clone().into_headers();
        let (mut trailers, mut metadata_truncated) = headers_to_entries(&headers);
        // tonic separates this binary trailer from the metadata map.
        if !status.details().is_empty() {
            if trailers.len() < MAX_GRPC_METADATA_ENTRIES {
                trailers.push(GrpcMetadataEntry {
                    name: "grpc-status-details-bin".into(),
                    value: STANDARD.encode(status.details()),
                });
            } else {
                metadata_truncated = true;
            }
        }
        self.sink.finish(GrpcClientEventKind::Finished {
            ok: code == 0,
            status_code: Some(code),
            status_name: Some(grpc_status_name(code).into()),
            status_message: Some(status.message().to_string()),
            error_code: None,
            trailers,
            metadata_truncated,
            duration_ms: self.sink.elapsed_ms(),
        });
    }
}

fn normalize_endpoint_url(raw: &str) -> Result<String, GrpcClientError> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err(GrpcClientError::InvalidInput(
            "The gRPC server URL is required.".into(),
        ));
    }
    let url = Url::parse(trimmed).map_err(|error| {
        GrpcClientError::InvalidInput(format!("Invalid gRPC server URL: {error}"))
    })?;
    if !matches!(url.scheme(), "http" | "https") {
        return Err(GrpcClientError::InvalidInput(
            "The gRPC server URL must use http:// or https://.".into(),
        ));
    }
    if url.host_str().is_none() {
        return Err(GrpcClientError::InvalidInput(
            "The gRPC server URL must contain a host.".into(),
        ));
    }
    if !url.username().is_empty() || url.password().is_some() {
        return Err(GrpcClientError::InvalidInput(
            "The gRPC server URL must not contain credentials.".into(),
        ));
    }
    if url.path() != "/" || url.query().is_some() || url.fragment().is_some() {
        return Err(GrpcClientError::InvalidInput(
            "Enter only the server origin; the RPC method path comes from the selected descriptor method.".into(),
        ));
    }
    Ok(url.as_str().trim_end_matches('/').to_string())
}

fn build_request_headers(metadata: &[(String, String)]) -> Result<MetadataMap, GrpcClientError> {
    let mut headers = MetadataMap::new();
    for (raw_name, raw_value) in metadata {
        let name = raw_name.trim().to_ascii_lowercase();
        if name.is_empty()
            || name.starts_with(':')
            || name.chars().any(|c| c.is_control() || c.is_whitespace())
            || matches!(
                name.as_str(),
                "content-type"
                    | "content-length"
                    | "te"
                    | "host"
                    | "connection"
                    | "transfer-encoding"
                    | "upgrade"
                    | "grpc-encoding"
                    | "grpc-accept-encoding"
                    | "grpc-timeout"
                    | "grpc-status"
                    | "grpc-message"
                    | "grpc-status-details-bin"
            )
        {
            return Err(GrpcClientError::InvalidInput(format!(
                "gRPC metadata header '{raw_name}' is reserved or invalid."
            )));
        }
        let invalid_key =
            |_| GrpcClientError::InvalidInput(format!("Invalid gRPC metadata name '{raw_name}'."));
        if name.ends_with("-bin") {
            let key = MetadataKey::<Binary>::from_bytes(name.as_bytes()).map_err(invalid_key)?;
            let bytes = decode_binary_metadata(raw_value.trim()).map_err(|error| {
                GrpcClientError::InvalidInput(format!(
                    "Binary gRPC metadata '{raw_name}' must be Base64: {error}"
                ))
            })?;
            headers.append_bin(key, MetadataValue::from_bytes(&bytes));
        } else {
            let key = MetadataKey::<Ascii>::from_bytes(name.as_bytes()).map_err(invalid_key)?;
            let value = raw_value.parse::<MetadataValue<Ascii>>().map_err(|error| {
                GrpcClientError::InvalidInput(format!(
                    "Invalid value for gRPC metadata '{raw_name}': {error}"
                ))
            })?;
            headers.append(key, value);
        }
    }
    Ok(headers)
}

fn decode_binary_metadata(value: &str) -> Result<Vec<u8>, base64::DecodeError> {
    if value.ends_with('=') {
        STANDARD.decode(value)
    } else {
        base64::engine::general_purpose::STANDARD_NO_PAD.decode(value)
    }
}

fn headers_to_entries(headers: &HeaderMap) -> (Vec<GrpcMetadataEntry>, bool) {
    let mut entries = Vec::with_capacity(headers.len().min(MAX_GRPC_METADATA_ENTRIES));
    for (name, value) in headers {
        if entries.len() == MAX_GRPC_METADATA_ENTRIES {
            return (entries, true);
        }
        let make_entry = |value| GrpcMetadataEntry {
            name: name.as_str().to_owned(),
            value,
        };
        if let Ok(raw) = value.to_str() {
            if name.as_str().ends_with("-bin") {
                // Proxies may coalesce duplicate binary header values with commas.
                for part in raw.split(',').map(str::trim) {
                    if entries.len() == MAX_GRPC_METADATA_ENTRIES {
                        return (entries, true);
                    }
                    let encoded = match decode_binary_metadata(part) {
                        Ok(bytes) => STANDARD.encode(bytes),
                        Err(_) => {
                            tracing::warn!(
                                event = "grpc_invalid_binary_metadata",
                                "Showing malformed binary metadata as received"
                            );
                            part.to_owned()
                        }
                    };
                    entries.push(make_entry(encoded));
                }
            } else {
                entries.push(make_entry(raw.to_owned()));
            }
        } else {
            entries.push(make_entry(STANDARD.encode(value.as_bytes())));
        }
    }
    (entries, false)
}

fn is_grpc_content_type(headers: &HeaderMap) -> bool {
    let Some(value) = headers
        .get("content-type")
        .and_then(|value| value.to_str().ok())
    else {
        return false;
    };
    let media_type = value.split(';').next().unwrap_or("").trim();
    media_type.eq_ignore_ascii_case("application/grpc")
        || media_type
            .get(.."application/grpc+".len())
            .is_some_and(|prefix| prefix.eq_ignore_ascii_case("application/grpc+"))
}

/// Canonical gRPC status names. Unknown codes are rendered as `UNKNOWN`.
pub fn grpc_status_name(code: i32) -> &'static str {
    match code {
        0 => "OK",
        1 => "CANCELLED",
        2 => "UNKNOWN",
        3 => "INVALID_ARGUMENT",
        4 => "DEADLINE_EXCEEDED",
        5 => "NOT_FOUND",
        6 => "ALREADY_EXISTS",
        7 => "PERMISSION_DENIED",
        8 => "RESOURCE_EXHAUSTED",
        9 => "FAILED_PRECONDITION",
        10 => "ABORTED",
        11 => "OUT_OF_RANGE",
        12 => "UNIMPLEMENTED",
        13 => "INTERNAL",
        14 => "UNAVAILABLE",
        15 => "DATA_LOSS",
        16 => "UNAUTHENTICATED",
        _ => "UNKNOWN",
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use bytes::Bytes;
    use futures_util::{stream, StreamExt, TryStreamExt};
    use http::HeaderValue;
    use http_body::Frame;
    use http_body_util::{BodyExt, StreamBody};
    use hyper_util::rt::{TokioExecutor, TokioIo};
    use prost::Message;
    use prost_types::{
        field_descriptor_proto::{Label, Type},
        DescriptorProto, FieldDescriptorProto, FileDescriptorProto, FileDescriptorSet,
        MethodDescriptorProto, ServiceDescriptorProto,
    };
    use serde_json::json;
    use tokio::sync::mpsc;

    use super::*;

    #[test]
    fn event_fields_match_the_desktop_contract() {
        let payload = |event| {
            serde_json::to_value(GrpcClientEvent {
                call_id: "sample".into(),
                sequence: 1,
                elapsed_ms: 0,
                event,
            })
            .unwrap()
        };
        let message = payload(GrpcClientEventKind::ResponseMessage {
            index: 0,
            size_bytes: 2,
            message: Some(json!({})),
            decode_error: None,
            decode_error_message: None,
        });
        assert_eq!(
            message,
            json!({
                "callId": "sample", "sequence": 1, "elapsedMs": 0,
                "kind": "responseMessage", "index": 0, "sizeBytes": 2, "message": {}
            })
        );
        let finished = payload(GrpcClientEventKind::Finished {
            ok: true,
            status_code: Some(0),
            duration_ms: 5,
            status_name: Some("OK".into()),
            status_message: None,
            error_code: None,
            trailers: vec![],
            metadata_truncated: false,
        });
        assert_eq!(finished["durationMs"], 5);
        assert_eq!(finished["statusCode"], 0);
        assert_eq!(finished["statusName"], "OK");
    }

    #[test]
    fn binary_metadata_round_trips_arbitrary_bytes_and_duplicates() {
        let headers = build_request_headers(&[
            ("x-id-bin".into(), "AP8=".into()),
            ("x-id-bin".into(), "YWJj".into()),
        ])
        .unwrap();
        let bytes = headers.get_bin("x-id-bin").unwrap().to_bytes().unwrap();
        assert_eq!(bytes.as_ref(), &[0, 255]);
        let (entries, truncated) = headers_to_entries(&headers.into_headers());
        assert!(!truncated);
        assert_eq!(entries[0].value, "AP8=");
        assert_eq!(entries[1].value, "YWJj");
    }

    #[test]
    fn coalesced_binary_metadata_is_limited_after_splitting() {
        for count in [MAX_GRPC_METADATA_ENTRIES, MAX_GRPC_METADATA_ENTRIES + 1] {
            let mut headers = HeaderMap::new();
            let value = vec!["YQ"; count].join(",");
            headers.insert("x-id-bin", value.parse().unwrap());

            let (entries, truncated) = headers_to_entries(&headers);

            assert_eq!(entries.len(), MAX_GRPC_METADATA_ENTRIES);
            assert_eq!(truncated, count > MAX_GRPC_METADATA_ENTRIES);
            assert!(entries.iter().all(|entry| entry.value == "YQ=="));
        }
    }

    #[test]
    fn binary_metadata_rejects_invalid_input() {
        assert!(build_request_headers(&[("x-id-bin".into(), "??".into())]).is_err());
    }

    type TestBody = http_body_util::combinators::UnsyncBoxBody<Bytes, hyper::Error>;

    fn test_descriptors() -> Arc<ParsedDescriptorSet> {
        fn field(name: &str, number: i32, field_type: Type) -> FieldDescriptorProto {
            FieldDescriptorProto {
                name: Some(name.into()),
                number: Some(number),
                label: Some(Label::Optional as i32),
                r#type: Some(field_type as i32),
                json_name: Some(name.into()),
                ..Default::default()
            }
        }
        let echo = DescriptorProto {
            name: Some("Echo".into()),
            field: vec![
                field("message", 1, Type::String),
                field("count", 2, Type::Int32),
                field("payload", 3, Type::Bytes),
            ],
            ..Default::default()
        };
        let method =
            |name: &str, client_streaming: bool, server_streaming: bool| MethodDescriptorProto {
                name: Some(name.into()),
                input_type: Some(".test.Echo".into()),
                output_type: Some(".test.Echo".into()),
                client_streaming: Some(client_streaming),
                server_streaming: Some(server_streaming),
                ..Default::default()
            };
        let service = ServiceDescriptorProto {
            name: Some("EchoService".into()),
            method: vec![
                method("Chat", true, true),
                method("Unary", false, false),
                method("Fail", false, false),
                method("Malformed", false, false),
                method("Plain", false, false),
            ],
            ..Default::default()
        };
        Arc::new(
            ParsedDescriptorSet::parse(
                &FileDescriptorSet {
                    file: vec![FileDescriptorProto {
                        name: Some("echo.proto".into()),
                        package: Some("test".into()),
                        message_type: vec![echo],
                        service: vec![service],
                        syntax: Some("proto3".into()),
                        ..Default::default()
                    }],
                }
                .encode_to_vec(),
            )
            .unwrap(),
        )
    }

    async fn echo_service(
        request: hyper::Request<hyper::body::Incoming>,
    ) -> Result<hyper::Response<TestBody>, std::convert::Infallible> {
        let path = request.uri().path().to_string();
        if path.ends_with("/Fail") || path.ends_with("/Malformed") {
            let details = if path.ends_with("/Malformed") {
                "!"
            } else {
                "AP8="
            };
            let body =
                StreamBody::new(stream::empty::<Result<Frame<Bytes>, hyper::Error>>().boxed())
                    .boxed_unsync();
            return Ok(hyper::Response::builder()
                .status(200)
                .header("content-type", "application/grpc")
                .header("grpc-status", "5")
                .header("grpc-message", "missing item")
                .header("grpc-status-details-bin", details)
                .body(body)
                .unwrap());
        }
        if path.ends_with("/Plain") {
            let body =
                StreamBody::new(stream::empty::<Result<Frame<Bytes>, hyper::Error>>().boxed())
                    .boxed_unsync();
            return Ok(hyper::Response::builder()
                .status(200)
                .header("content-type", "application/json")
                .body(body)
                .unwrap());
        }
        let mut trailers = HeaderMap::new();
        trailers.insert("grpc-status", HeaderValue::from_static("0"));
        trailers.insert("x-echo-trailer", HeaderValue::from_static("trailer-value"));
        let frames = request
            .into_body()
            .into_data_stream()
            .map_ok(Frame::data)
            .chain(stream::once(async move { Ok(Frame::trailers(trailers)) }));
        let body = StreamBody::new(frames.boxed()).boxed_unsync();
        Ok(hyper::Response::builder()
            .status(200)
            .header("content-type", "application/grpc")
            .header("x-echo-header", "header-value")
            .body(body)
            .unwrap())
    }

    async fn spawn_echo_server() -> (String, tokio::task::JoinHandle<()>) {
        let listener = tokio::net::TcpListener::bind(("127.0.0.1", 0))
            .await
            .unwrap();
        let addr = listener.local_addr().unwrap();
        let server = tokio::spawn(async move {
            while let Ok((socket, _)) = listener.accept().await {
                let service = hyper::service::service_fn(echo_service);
                tokio::spawn(async move {
                    let _ = hyper::server::conn::http2::Builder::new(TokioExecutor::new())
                        .serve_connection(TokioIo::new(socket), service)
                        .await;
                });
            }
        });
        (format!("http://{addr}"), server)
    }

    fn config(
        call_id: &str,
        url: &str,
        method_path: &str,
        initial: Option<&str>,
    ) -> GrpcClientStartConfig {
        GrpcClientStartConfig {
            call_id: call_id.into(),
            url: url.into(),
            method_path: method_path.into(),
            descriptors: test_descriptors(),
            metadata: vec![("x-test".into(), "value".into())],
            initial_message_json: initial.map(str::to_string),
        }
    }

    async fn next_event(rx: &mut mpsc::UnboundedReceiver<GrpcClientEvent>) -> GrpcClientEvent {
        tokio::time::timeout(Duration::from_secs(5), rx.recv())
            .await
            .expect("timed out waiting for a gRPC client event")
            .expect("gRPC client event channel closed")
    }

    async fn next_message(
        rx: &mut mpsc::UnboundedReceiver<GrpcClientEvent>,
        request: bool,
    ) -> serde_json::Value {
        loop {
            let event = next_event(rx).await;
            match (event.event, request) {
                (GrpcClientEventKind::RequestMessage { message, .. }, true)
                | (
                    GrpcClientEventKind::ResponseMessage {
                        message: Some(message),
                        ..
                    },
                    false,
                ) => return message,
                (
                    GrpcClientEventKind::Finished {
                        ok, status_name, ..
                    },
                    _,
                ) => panic!("call finished before the expected message: {ok} {status_name:?}"),
                _ => {}
            }
        }
    }

    async fn next_finished(
        rx: &mut mpsc::UnboundedReceiver<GrpcClientEvent>,
    ) -> (
        bool,
        Option<i32>,
        Option<String>,
        Option<String>,
        Vec<GrpcMetadataEntry>,
    ) {
        loop {
            let event = next_event(rx).await;
            if let GrpcClientEventKind::Finished {
                ok,
                status_code,
                status_name,
                error_code,
                trailers,
                ..
            } = event.event
            {
                return (ok, status_code, status_name, error_code, trailers);
            }
        }
    }

    #[tokio::test]
    async fn bidi_echo_streams_both_directions_before_half_close() {
        let (url, server) = spawn_echo_server().await;
        let manager = GrpcClientManager::default();
        let (events_tx, mut events_rx) = mpsc::unbounded_channel();
        let started = manager
            .start(
                config("bidi", &url, "/test.EchoService/Chat", None),
                move |event| {
                    let _ = events_tx.send(event);
                },
            )
            .unwrap();
        assert_eq!(started.input_type, "test.Echo");
        assert!(started.client_streaming && started.server_streaming);

        manager
            .send_message("bidi", r#"{"message":"first","count":1}"#)
            .await
            .unwrap();
        assert_eq!(
            next_message(&mut events_rx, true).await,
            json!({"message":"first","count":1})
        );
        assert_eq!(
            next_message(&mut events_rx, false).await,
            json!({"message":"first","count":1})
        );

        manager
            .send_message("bidi", r#"{"message":"second","count":2,"payload":"AQI="}"#)
            .await
            .unwrap();
        assert_eq!(
            next_message(&mut events_rx, false).await,
            json!({"message":"second","count":2,"payload":"AQI="})
        );
        assert!(manager.half_close("bidi").unwrap());
        let (ok, code, name, error_code, trailers) = next_finished(&mut events_rx).await;
        assert!(ok);
        assert_eq!(code, Some(0));
        assert_eq!(name.as_deref(), Some("OK"));
        assert!(error_code.is_none());
        assert!(trailers
            .iter()
            .any(|entry| { entry.name == "x-echo-trailer" && entry.value == "trailer-value" }));
        for _ in 0..20 {
            if manager.active_count() == 0 {
                break;
            }
            tokio::task::yield_now().await;
        }
        assert_eq!(manager.active_count(), 0);
        assert_eq!(
            manager.half_close("bidi").unwrap_err().code(),
            "GRPC_CALL_NOT_FOUND"
        );
        server.abort();
    }

    #[tokio::test]
    async fn unary_call_decodes_response_and_reports_nonzero_status() {
        let (url, server) = spawn_echo_server().await;
        let manager = GrpcClientManager::default();
        let (events_tx, mut events_rx) = mpsc::unbounded_channel();
        manager
            .start(
                config(
                    "unary",
                    &url,
                    "/test.EchoService/Unary",
                    Some(r#"{"message":"hello"}"#),
                ),
                move |event| {
                    let _ = events_tx.send(event);
                },
            )
            .unwrap();
        assert_eq!(
            manager
                .send_message("unary", "{}")
                .await
                .unwrap_err()
                .code(),
            "GRPC_CALL_NOT_OPEN"
        );
        assert_eq!(
            next_message(&mut events_rx, true).await,
            json!({"message":"hello"})
        );
        assert_eq!(
            next_message(&mut events_rx, false).await,
            json!({"message":"hello"})
        );
        let (ok, code, name, error_code, _) = next_finished(&mut events_rx).await;
        assert!(ok && code == Some(0) && name.as_deref() == Some("OK"));
        assert!(error_code.is_none());

        let (events_tx, mut events_rx) = mpsc::unbounded_channel();
        manager
            .start(
                config(
                    "fail",
                    &url,
                    "/test.EchoService/Fail",
                    Some(r#"{"message":"ignored"}"#),
                ),
                move |event| {
                    let _ = events_tx.send(event);
                },
            )
            .unwrap();
        let (ok, code, name, error_code, trailers) = next_finished(&mut events_rx).await;
        assert!(!ok);
        assert_eq!(code, Some(5));
        assert_eq!(name.as_deref(), Some("NOT_FOUND"));
        assert!(error_code.is_none());
        assert!(trailers
            .iter()
            .any(|t| t.name == "grpc-status-details-bin" && t.value == "AP8="));

        let (events_tx, mut events_rx) = mpsc::unbounded_channel();
        manager
            .start(
                config(
                    "plain",
                    &url,
                    "/test.EchoService/Plain",
                    Some(r#"{"message":"ignored"}"#),
                ),
                move |event| {
                    let _ = events_tx.send(event);
                },
            )
            .unwrap();
        let (ok, code, _, error_code, _) = next_finished(&mut events_rx).await;
        assert!(!ok);
        assert_eq!(code, None);
        assert_eq!(
            error_code.as_deref(),
            Some("GRPC_CLIENT_INVALID_CONTENT_TYPE")
        );
        server.abort();
    }

    #[tokio::test]
    async fn malformed_status_releases_the_slot_and_finishes_once() {
        let (url, server) = spawn_echo_server().await;
        let manager = GrpcClientManager::default();
        let (tx, mut rx) = mpsc::unbounded_channel();
        manager
            .start(
                config("bad", &url, "/test.EchoService/Malformed", Some("{}")),
                move |event| {
                    let _ = tx.send(event);
                },
            )
            .unwrap();
        let (ok, _, _, error_code, _) = next_finished(&mut rx).await;
        assert!(!ok);
        assert_eq!(error_code.as_deref(), Some("GRPC_CLIENT_DRIVER_FAILED"));
        assert!(tokio::time::timeout(Duration::from_secs(2), rx.recv())
            .await
            .unwrap()
            .is_none());
        assert_eq!(manager.active_count(), 0);
        assert!(manager.reserve("bad").is_ok());
        server.abort();
    }

    #[tokio::test]
    async fn validates_inputs_enforces_call_lifetime_and_cancels() {
        let (url, server) = spawn_echo_server().await;
        let manager = GrpcClientManager::default();
        assert_eq!(
            manager
                .start(
                    config(
                        "bad-json",
                        &url,
                        "/test.EchoService/Unary",
                        Some(r#"{"unknown":1}"#),
                    ),
                    |_| {}
                )
                .unwrap_err()
                .code(),
            "INVALID_ARGUMENT"
        );
        assert_eq!(
            manager
                .start(
                    config(
                        "bad-url",
                        "ftp://localhost",
                        "/test.EchoService/Unary",
                        Some("{}")
                    ),
                    |_| {}
                )
                .unwrap_err()
                .code(),
            "INVALID_INPUT"
        );
        let mut bad_metadata = config("bad-metadata", &url, "/test.EchoService/Unary", Some("{}"));
        bad_metadata.metadata = vec![("te".into(), "trailers".into())];
        assert_eq!(
            manager.start(bad_metadata, |_| {}).unwrap_err().code(),
            "INVALID_INPUT"
        );
        let (events_tx, mut events_rx) = mpsc::unbounded_channel();
        manager
            .start(
                config("open", &url, "/test.EchoService/Chat", None),
                move |event| {
                    let _ = events_tx.send(event);
                },
            )
            .unwrap();
        assert_eq!(
            manager
                .start(config("open", &url, "/test.EchoService/Chat", None), |_| {})
                .unwrap_err()
                .code(),
            "INVALID_INPUT"
        );
        assert!(manager.cancel("open"));
        assert!(!manager.cancel("open"));
        let (ok, code, name, error_code, _) = next_finished(&mut events_rx).await;
        assert!(!ok);
        assert_eq!(code, Some(1));
        assert_eq!(name.as_deref(), Some("CANCELLED"));
        assert!(error_code.is_none());
        assert_eq!(
            manager.send_message("open", "{}").await.unwrap_err().code(),
            "GRPC_CALL_NOT_FOUND"
        );
        server.abort();
    }

    #[tokio::test]
    async fn cancellation_during_descriptor_loading_prevents_the_direct_call() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let manager = GrpcClientManager::default();
        let reservation = manager.reserve("loading").unwrap();
        let (entered_tx, entered_rx) = oneshot::channel();
        let (resume_tx, resume_rx) = oneshot::channel();
        let (events_tx, mut events_rx) = mpsc::unbounded_channel();
        let worker = tokio::task::spawn_blocking(move || {
            reservation.ensure_pending().unwrap();
            entered_tx.send(()).unwrap();
            resume_rx.blocking_recv().unwrap();
            reservation.start(
                config("loading", &url, "/test.EchoService/Unary", Some("{}")),
                move |event| {
                    let _ = events_tx.send(event);
                },
            )
        });

        entered_rx.await.unwrap();
        assert!(manager.cancel("loading"));
        assert!(!manager.cancel("loading"));
        resume_tx.send(()).unwrap();

        assert!(matches!(
            worker.await.unwrap(),
            Err(GrpcClientError::CallNotFound)
        ));
        assert_eq!(manager.active_count(), 0);
        assert!(events_rx.try_recv().is_err());
        assert!(
            tokio::time::timeout(Duration::from_millis(100), listener.accept())
                .await
                .is_err()
        );
    }

    #[test]
    fn cancelled_workers_still_count_toward_the_call_limit_until_they_exit() {
        let manager = GrpcClientManager::default();
        let mut workers = (0..MAX_CONCURRENT_GRPC_CLIENT_CALLS)
            .map(|index| manager.reserve(&format!("worker-{index}")).unwrap())
            .collect::<Vec<_>>();

        assert!(manager.cancel("worker-0"));
        assert!(matches!(
            manager.reserve("extra"),
            Err(GrpcClientError::TooManyCalls)
        ));
        assert!(matches!(
            manager.reserve("worker-0"),
            Err(GrpcClientError::InvalidInput(_))
        ));

        drop(workers.remove(0));
        let replacement = manager.reserve("worker-0").unwrap();
        assert_eq!(manager.active_count(), MAX_CONCURRENT_GRPC_CLIENT_CALLS);
        drop((workers, replacement));
        assert_eq!(manager.active_count(), 0);
    }

    #[test]
    fn invalid_start_releases_its_reservation_for_retry() {
        let manager = GrpcClientManager::default();
        let reservation = manager.reserve("retry").unwrap();

        let result = reservation.start(
            config(
                "retry",
                "ftp://localhost",
                "/test.EchoService/Unary",
                Some("{}"),
            ),
            |_| {},
        );

        assert!(matches!(result, Err(GrpcClientError::InvalidInput(_))));
        assert!(manager.reserve("retry").is_ok());
    }

    #[tokio::test]
    async fn start_can_run_on_a_blocking_worker_like_the_desktop_command() {
        let (url, server) = spawn_echo_server().await;
        let manager = GrpcClientManager::default();
        let (events_tx, mut events_rx) = mpsc::unbounded_channel();
        let worker_manager = manager.clone();
        let started = tokio::task::spawn_blocking(move || {
            worker_manager.start(
                config(
                    "blocking-worker",
                    &url,
                    "/test.EchoService/Unary",
                    Some(r#"{"message":"from worker"}"#),
                ),
                move |event| {
                    let _ = events_tx.send(event);
                },
            )
        })
        .await
        .unwrap()
        .unwrap();
        assert_eq!(started.call_id, "blocking-worker");
        let (ok, code, _, _, _) = next_finished(&mut events_rx).await;
        assert!(ok && code == Some(0));
        server.abort();
    }
}
