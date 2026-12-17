use super::common::*;
use super::multipart::{build_multipart_body_bytes, MultipartEntry};
use base64::{engine::general_purpose::STANDARD as BASE64_STANDARD, Engine as _};

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SendComposedRequestInput {
    #[allow(dead_code)]
    pub workspace_id: String,
    pub method: String,
    pub url: String,
    pub headers: Vec<ProxyHeaderEntry>,
    pub body: Option<String>,
    /// Standard base64 raw request bytes. When present (and no structured
    /// multipart parts are supplied) it takes precedence over `body`, so binary
    /// or base64-only captured bodies are sent byte-for-byte.
    #[serde(default)]
    pub body_base64: Option<String>,
    #[serde(default)]
    pub multipart_entries: Option<Vec<MultipartEntry>>,
}

/// Upper bound for a decoded `bodyBase64` payload, aligned with the proxy's
/// decompressed-body ceiling (64 MiB, `proxy-core/src/http_io/body_decode.rs`):
/// every body the capture/import pipeline can produce stays repeatable, while
/// multi-hundred-MiB payloads — which the JSON IPC path would hold as several
/// simultaneous copies — fail fast with INVALID_INPUT before decoding.
const MAX_BODY_BASE64_DECODED_BYTES: usize = 64 * 1024 * 1024;

fn decode_body_base64(encoded: &str) -> Result<Vec<u8>, String> {
    decode_body_base64_bounded(encoded, MAX_BODY_BASE64_DECODED_BYTES)
}

fn decode_body_base64_bounded(encoded: &str, max_decoded: usize) -> Result<Vec<u8>, String> {
    // Estimate the decoded size from the encoded length (3 bytes per 4
    // base64 characters, minus the `=` padding) so an oversized payload is
    // rejected before the decode allocates its Vec.
    let padding = encoded
        .as_bytes()
        .iter()
        .rev()
        .take_while(|byte| **byte == b'=')
        .count()
        .min(2);
    let estimated_decoded = encoded.len() / 4 * 3 - padding;
    if estimated_decoded > max_decoded {
        return Err(app_error(
            ERR_INVALID_INPUT,
            format!(
                "request bodyBase64 of about {estimated_decoded} bytes exceeds the bodyBase64 budget of {max_decoded} bytes"
            ),
        ));
    }
    BASE64_STANDARD.decode(encoded.as_bytes()).map_err(|error| {
        app_error(
            ERR_INVALID_INPUT,
            format!("invalid request bodyBase64: {error}"),
        )
    })
}

async fn execute_composed_request(
    input: SendComposedRequestInput,
) -> Result<ProxySessionDetail, String> {
    let has_multipart = matches!(&input.multipart_entries, Some(entries) if !entries.is_empty());
    let detail = if has_multipart {
        // C3: Rust is the single multipart-encoding authority. The
        // renderer supplies structured parts (text values + file paths);
        // bytes are read and assembled here, and the content-type header
        // is guaranteed to carry the generated boundary.
        let entries = input.multipart_entries.unwrap_or_default();
        let boundary = format!(
            "----AIProxyBoundary{}",
            chrono::Utc::now().timestamp_millis()
        );
        // Attachment problems (expired token, unreadable/oversized file,
        // invalid part Content-Type) are request-input failures, so they
        // surface as INVALID_INPUT rather than a bare string (API_SPEC 4.2).
        // Building multipart reads attachment files and takes the global
        // attachment-token lock, so keep it off the async executor (P1-3).
        let boundary_for_build = boundary.clone();
        let built = run_blocking_command("send_composed_request_multipart", move || {
            // Return the build result inside Ok so the structured
            // INVALID_INPUT payload is not mistaken for a blocking-task
            // join failure by the outer map_err below.
            Ok::<_, String>(
                build_multipart_body_bytes(&entries, &boundary_for_build)
                    .map_err(|error| app_error(ERR_INVALID_INPUT, error)),
            )
        })
        .await
        .map_err(|error| {
            app_error(
                ERR_INTERNAL,
                format!("send composed request multipart: {error}"),
            )
        })?;
        let body_bytes = built?.unwrap_or_default();
        let mut headers = input.headers;
        if !headers
            .iter()
            .any(|header| header.name.eq_ignore_ascii_case("content-type"))
        {
            headers.push(ProxyHeaderEntry {
                name: "Content-Type".to_string(),
                value: format!("multipart/form-data; boundary={boundary}"),
                is_pseudo: None,
            });
        }
        send_direct_request_bytes(input.method, input.url, headers, Some(body_bytes))
            .await
            .map_err(|error| app_error(ERR_INTERNAL, format!("send composed request: {error}")))?
    } else if input.body_base64.is_some() {
        // P1-7: raw request bytes (binary or base64-only captured bodies) are
        // decoded here and passed straight to the byte send path. The transport
        // recomputes Content-Length from the actual bytes (stale captured
        // Content-Length/Transfer-Encoding headers are stripped downstream).
        // Base64 decoding of a large captured body is CPU-bound, so run it on
        // the blocking pool rather than parking the async executor.
        let encoded = input.body_base64.unwrap_or_default();
        let decoded = run_blocking_command("send_composed_request_base64", move || {
            Ok::<_, String>(decode_body_base64(&encoded))
        })
        .await
        .map_err(|error| {
            app_error(
                ERR_INTERNAL,
                format!("send composed request base64: {error}"),
            )
        })?;
        let body_bytes = decoded?;
        send_direct_request_bytes(input.method, input.url, input.headers, Some(body_bytes))
            .await
            .map_err(|error| app_error(ERR_INTERNAL, format!("send composed request: {error}")))?
    } else {
        send_direct_request(input.method, input.url, input.headers, input.body)
            .await
            .map_err(|error| app_error(ERR_INTERNAL, format!("send composed request: {error}")))?
    };
    Ok(detail)
}

#[tauri::command]
pub async fn send_composed_request(
    input: SendComposedRequestInput,
    state: State<'_, Arc<AppState>>,
) -> Result<ProxySessionDetail, String> {
    let detail = execute_composed_request(input).await?;
    let session_id = detail.id.clone();
    state.upsert_session_async(detail.clone()).await;

    tracing::info!(
        component = "desktop.commands",
        event = "send_composed_request_succeeded",
        session_id = %session_id,
        status_code = %detail.summary.status_code,
        "send_composed_request_succeeded"
    );

    Ok(detail)
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpListener;

    fn test_input(
        url: String,
        headers: Vec<ProxyHeaderEntry>,
        body: Option<String>,
        body_base64: Option<String>,
    ) -> SendComposedRequestInput {
        SendComposedRequestInput {
            workspace_id: "default".to_string(),
            method: "POST".to_string(),
            url,
            headers,
            body,
            body_base64,
            multipart_entries: None,
        }
    }

    /// Regression test: multipart build failures at the command boundary must
    /// be structured app_error payloads (API_SPEC 4.2), not bare strings.
    #[test]
    fn multipart_build_error_maps_to_invalid_input_app_error() {
        let build_error = "attachment 'a.bin': attachment token expired";
        // Mirrors the map_err closure in send_composed_request.
        let error = app_error(ERR_INVALID_INPUT, build_error);
        let parsed: serde_json::Value = serde_json::from_str(&error).expect("valid JSON");

        assert_eq!(parsed["code"], "INVALID_INPUT");
        assert_eq!(parsed["message"], build_error);
    }

    /// Regression test: send_direct_request(_bytes) failures at the command
    /// boundary surface as INTERNAL_ERROR with the underlying cause preserved.
    #[test]
    fn send_failure_maps_to_internal_app_error() {
        let send_error = "invalid URL 'notaurl': relative URL without a base";
        // Mirrors the map_err closures in send_composed_request.
        let error = app_error(ERR_INTERNAL, format!("send composed request: {send_error}"));
        let parsed: serde_json::Value = serde_json::from_str(&error).expect("valid JSON");

        assert_eq!(parsed["code"], "INTERNAL_ERROR");
        assert!(parsed["message"]
            .as_str()
            .expect("message string")
            .contains(send_error));
    }

    #[test]
    fn decode_body_base64_preserves_raw_bytes_and_rejects_invalid() {
        let raw = vec![0x00, 0xff, 0x80, 0xc3, 0x28, 0x0a, 0x0d, 0x7f];
        let encoded = BASE64_STANDARD.encode(&raw);
        assert_eq!(decode_body_base64(&encoded).unwrap(), raw);
        assert_eq!(decode_body_base64("").unwrap(), Vec::<u8>::new());

        let error = decode_body_base64("!!!not-base64!!!")
            .expect_err("invalid base64 must fail before any network send");
        let parsed: serde_json::Value = serde_json::from_str(&error).expect("valid JSON");
        assert_eq!(parsed["code"], "INVALID_INPUT");
        assert!(parsed["message"]
            .as_str()
            .expect("message string")
            .contains("invalid request bodyBase64"));
    }

    #[test]
    fn decode_body_base64_rejects_payloads_over_the_budget_before_decoding() {
        // The budget is aligned with the proxy's decompressed-body ceiling:
        // every body the capture/import pipeline can produce stays
        // repeatable, while multi-hundred-MiB payloads fail fast instead of
        // holding several in-memory copies of the JSON IPC payload.
        assert_eq!(MAX_BODY_BASE64_DECODED_BYTES, 64 * 1024 * 1024);

        let sixteen = BASE64_STANDARD.encode(vec![0u8; 16]);
        assert!(
            decode_body_base64_bounded(&sixteen, 16).is_ok(),
            "a payload exactly at the budget must decode"
        );
        let seventeen = BASE64_STANDARD.encode(vec![0u8; 17]);
        let error = decode_body_base64_bounded(&seventeen, 16)
            .expect_err("a payload over the budget must fail before decoding");
        let parsed: serde_json::Value = serde_json::from_str(&error).expect("valid JSON");
        assert_eq!(parsed["code"], "INVALID_INPUT");
        assert!(parsed["message"]
            .as_str()
            .expect("message string")
            .contains("exceeds the bodyBase64 budget"));
    }

    #[tokio::test]
    async fn multipart_build_failure_through_blocking_pool_keeps_invalid_input_error() {
        let input = SendComposedRequestInput {
            workspace_id: "default".to_string(),
            method: "POST".to_string(),
            url: "http://127.0.0.1:1/upload".to_string(),
            headers: vec![],
            body: None,
            body_base64: None,
            multipart_entries: Some(vec![MultipartEntry::File {
                name: "file".to_string(),
                file_name: "a.bin".to_string(),
                file_token: "unused".to_string(),
                content_type: Some("text/plain\r\nX-Injected: 1".to_string()),
            }]),
        };
        let error = execute_composed_request(input)
            .await
            .expect_err("invalid multipart part content type must fail");
        let parsed: serde_json::Value = serde_json::from_str(&error).expect("valid JSON");

        assert_eq!(parsed["code"], "INVALID_INPUT");
        assert!(parsed["message"]
            .as_str()
            .expect("message string")
            .contains("Content-Type"));
    }

    #[tokio::test]
    async fn composed_request_body_base64_reaches_upstream_byte_for_byte() {
        let boundary = "----AIProxySyntheticBoundary7MA4YWxkTrZu0gW";
        let mut body_bytes = format!(
            "--{boundary}\r\nContent-Disposition: form-data; name=\"file\"; filename=\"blob.bin\"\r\nContent-Type: application/octet-stream\r\n\r\n"
        )
        .into_bytes();
        // Non-UTF-8 file payload plus bare CR/LF bytes: any text round-trip
        // (UTF-8 decode/re-encode, JS Latin-1 atob) would corrupt these.
        body_bytes.extend_from_slice(&[0x00, 0xff, 0xc3, 0x28, 0x80, 0x0a, 0x0d, 0x7f]);
        body_bytes.extend_from_slice(format!("\r\n--{boundary}--\r\n").as_bytes());

        let listener = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
        let addr = listener.local_addr().unwrap();
        let upstream = tokio::spawn(async move {
            let (mut stream, _) = listener.accept().await.unwrap();
            let mut head = Vec::new();
            let mut byte = [0u8; 1];
            while !head.ends_with(b"\r\n\r\n") {
                stream.read_exact(&mut byte).await.unwrap();
                head.push(byte[0]);
            }
            let head_text = String::from_utf8(head).unwrap();
            let content_length = head_text
                .lines()
                .find_map(|line| {
                    let (name, value) = line.split_once(':')?;
                    if name.eq_ignore_ascii_case("content-length") {
                        value.trim().parse::<usize>().ok()
                    } else {
                        None
                    }
                })
                .expect("upstream must receive a transport-computed Content-Length");
            let mut received_body = vec![0u8; content_length];
            stream.read_exact(&mut received_body).await.unwrap();
            stream
                .write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: close\r\n\r\nok")
                .await
                .unwrap();
            (head_text, received_body)
        });

        // Stale transport headers from a captured request must not leak to the
        // upstream: the sender computes them from the actual byte body.
        let headers = vec![
            ProxyHeaderEntry {
                name: "Content-Type".to_string(),
                value: format!("multipart/form-data; boundary={boundary}"),
                is_pseudo: None,
            },
            ProxyHeaderEntry {
                name: "Content-Length".to_string(),
                value: "1".to_string(),
                is_pseudo: None,
            },
            ProxyHeaderEntry {
                name: "Transfer-Encoding".to_string(),
                value: "chunked".to_string(),
                is_pseudo: None,
            },
        ];
        let input = test_input(
            format!("http://{addr}/upload"),
            headers,
            Some("stale text body".to_string()),
            Some(BASE64_STANDARD.encode(&body_bytes)),
        );
        let detail = execute_composed_request(input)
            .await
            .expect("composed base64 request should succeed");
        let (received_head, received_body) = upstream.await.unwrap();

        assert_eq!(received_body, body_bytes);
        assert!(
            received_head
                .to_ascii_lowercase()
                .contains(&format!("content-length: {}\r\n", body_bytes.len())),
            "upstream must see the actual byte length, not the stale header: {received_head}"
        );
        assert!(
            !received_head
                .to_ascii_lowercase()
                .contains("transfer-encoding"),
            "hop-by-hop transfer-encoding must be stripped: {received_head}"
        );
        assert!(
            received_head.to_ascii_lowercase().contains(&format!(
                "content-type: multipart/form-data; boundary={}",
                boundary.to_ascii_lowercase()
            )),
            "original multipart Content-Type must be preserved: {received_head}"
        );
        assert_eq!(detail.summary.status_code, 200);
        assert_eq!(detail.timing_source.as_deref(), Some("compose"));
        assert_eq!(
            detail
                .request_body
                .as_ref()
                .expect("request body captured")
                .read_bytes()
                .unwrap(),
            body_bytes
        );
    }
}
