# Streaming Responses & Workspace Scope

This guide explains the runtime boundaries in this version: which SSE and gRPC responses are forwarded incrementally, the scope of live inspection, and which workspace the Rules and Throttling pages act on.

## Workspace scope for rules and throttling

- Rule lists (Rewrite, Map, DNS, Script, Throttling) and import/export follow the **active capture workspace** reported by proxy status. While that status is still loading, the UI falls back to `default`.
- These pages have no workspace-switch control in this version. The active workspace changes when an Agent or another client loads a workspace through the desktop control surface; the proxy status area shows the active workspace.
- Saves, deletes, batch deletes, reorders, imports and exports all follow that workspace. Imported rules get fresh ids, arrive **disabled**, and are written to the workspace that was active **when the import preview opened**; switching workspace while the preview is open does not retarget the import.
- Changing the active workspace remounts the rule and throttling editors; workspace-scoped drafts and selections (including open delete confirmations and the 15-minute temporary-enable timer) are reset, and a dismissible notice at the top of the page announces the reset. Breakpoint rules are workspace-independent, so the breakpoint tab does not remount on a switch and an in-progress breakpoint draft is preserved.
- Throttle profile ids are global. A cross-workspace import gives every profile that does not already exist in the target workspace a fresh id and remaps imported throttle rules to it; profiles already in the target workspace are kept and are not overwritten.
- If you import only throttle rules (profiles unchecked), a rule is imported only when its profile already exists in the target workspace. Rules whose profile is neither imported nor present in the target workspace are skipped and counted as failed. If an imported profile fails to save, rules that depend on it are skipped too.

### Runtime counters are process-wide

The **Hits**, **Drops**, and **Delay** pills on the Throttling page are cumulative counters for the entire proxy process, across **all workspaces**, since the proxy started. They are not per-workspace totals and do not change when you switch workspaces; one global cache entry backs them. Use captured sessions / Throttling traces when you need to attribute individual hits to a workspace or rule.

## When SSE and gRPC responses stream

Two response families can use the live streaming path, provided the request is not `HEAD` and the response is not 1xx, 204, or 304:

- **SSE**: response `Content-Type` is `text/event-stream`.
- **gRPC / gRPC-Web**: request or response `Content-Type` is `application/grpc`, `application/grpc+proto`, `application/grpc-web[+proto]`, or `application/grpc-web-text[+proto]`. When the rule gate allows streaming, the gRPC request body is forwarded from its first byte and the response is delivered frame by frame; see the next section for the exact gate.

### SSE

- Response-stage Rewrite rules with **header actions only** still stream; headers are changed before they are sent to the client.
- Response-stage **body field rewrites** (`fields` / `existingFields`) still stream: each complete SSE event (CRLF / LF / CR line endings, multi-line `data:`, and an optional leading UTF-8 BOM) is transformed and forwarded as soon as upstream flushes it. Non-JSON event data passes through unchanged with an error trace. Each event buffer is capped at 1 MiB; past the limit the buffered prefix is flushed unchanged and the rest of the stream stops being rewritten and passes through.
- Response-stage **throttling** still streams: latency and packet loss run before the response head is sent (loss returns 504 and records a session), and bandwidth shapes the live body per frame.
- Response-stage **scripts**, **breakpoints**, and whole-body **`replace`** rewrites need the complete body and stay on the buffered path until upstream finishes.
- Compressed responses (e.g. `Content-Encoding: gzip` / `br`) matching a body field rewrite fall back to the buffered path: they are fully decoded, rewritten per event, and returned as plain SSE; header-only rewrites still stream compressed responses.

Before sending the response head for a body field rewrite, upstream `Content-Length`, `Content-Encoding`, `content-md5`, `digest`, `content-digest`, `repr-digest`, and `ETag` are stripped conservatively; matching response header rewrite actions then run in priority order, so headers they set explicitly are kept. Framing headers (`Content-Length` / `Transfer-Encoding`) are recomputed by the proxy for the streamed body. SSE session capture records the rewritten body the client actually received.

Request-stage rules still apply before the upstream call. Other media types (NDJSON, long polling, large downloads) do not use this SSE streaming path and stay on the buffered/spooled path; gRPC has the streaming scope below.

### gRPC / gRPC-Web

- **Requests do not wait for EOF**: only when no request-stage rule needs the whole body (Rewrite, Map Local, Script, Breakpoint, request Throttle), no response-stage Script matches, and this is not a WebSocket upgrade does a gRPC request stream and get captured from its first byte. It does not wait for the full `Content-Length` or client half-close. Interactive or bidirectional RPCs in which the client sends message one, waits for a reply, and then sends message two therefore do not deadlock inside the proxy. Matching those rules keeps the full-buffer path, including the existing 413 behavior above 20 MiB.
- **Response streaming gate**: when no response Script, Breakpoint, body field rewrite (`fields` / `existingFields`), or whole-body `replace` needs the complete body, the gRPC response streams frame by frame. Response header rewrites and response throttling still apply to the stream. The SSE text field rewriter is never used for gRPC; a matching body rewrite falls back to the buffered path. A buffered side produces no new live frames; after completion, the stored body can be decoded offline.
- **Capture and trailers**: both directions still capture at most the first **20 MiB**. The upstream HTTP/2 request gets `TE: trailers` for native gRPC. Response trailers are captured on both streaming and buffered paths and follow the forwarding rules above. A stream reset or timeout marks the session truncated/failed instead of presenting the prefix as a complete body.
- **Shared idle budget**: while waiting for the response head or upstream frames, streaming gRPC uses the default **10-minute** bidirectional `GrpcIdle` budget. The RPC times out only when neither the request nor the response direction has data progress; the SSE 30-second upstream-silence ceiling no longer applies. A client that stops reading entirely and fills the bounded downstream channel is still terminated by the independent 30-second consumer-stall limit and recorded as `client_write_stalled`. Other connection and configured timeouts still apply.
- **Live inspection is not durable**: the desktop proxy keeps a bounded window of recent frames for in-flight sessions (at most 256 frames / 1 MiB per session, 256 KiB per payload, and 32 active sessions). The Protobuf tab polls it and decodes previews on demand. It writes no database rows, never enters MCP / AI / HAR, and provides no message injection or field rewriting. See [Live gRPC timeline](./protobuf-grpc.md#in-flight-grpc--grpc-web-sessions-live-timeline) for scope, issues, and limits.

### During a stream

- Response headers, data frames, and trailers are forwarded as upstream flushes them, so the client can receive events while the upstream request is still open.
- **Response trailers** are captured into the session on both streaming and buffered paths. Forwarding: HTTP/2 forwards them directly; HTTP/1.1 forwards them only when the client sent `TE: trailers` and upstream declared the names in a `Trailer` header. The HTTP/1.1 `Trailer` response header lists only the names actually allowed to forward. Pseudo-headers, hop-by-hop/connection fields, routing/auth/payload-control fields, and other illegal trailers are filtered. After a body rewrite, integrity/signature fields tied to the original body (`digest`, `content-md5`, `etag`, `signature`, etc.) are removed from both the wire and the session, while status fields such as `grpc-status` remain.
- Session capture keeps only the first **20 MiB** of the streamed body and keeps counting the total bytes; the session is marked truncated beyond that. Streamed SSE bodies are not written to the response spool.
- The terminal session record is emitted when the stream ends, the upstream fails, or the client disconnects. Once response headers have been sent, an upstream failure cannot be turned into a 502; the client sees an interrupted stream and the session records the upstream error (`upstream_timeout` or `upstream_reset`).
- The idle ceiling is **30 seconds** by default (`ResponseBodyReadIdle`). It applies both to upstream silence and to a client that stops reading. An independent pump task drives every stream, so a client holding the socket open without reading cannot pin the upstream connection or pool lease indefinitely: if the bounded client-side channel is full and no progress occurs for the idle ceiling, the proxy terminates the stream, releases the upstream connection, and records a session failure (`client_write_stalled`). The client body then reports an error when read.
- If the client disconnects, the session is recorded as `client_closed` with the partial captured body.
- Session capture remains bounded and best-effort. Terminal session records go through a byte-budgeted capture queue with a bounded send wait; under sustained overload a terminal record can be dropped with a warning instead of slowing proxy traffic.

## Verify it

1. Create a response-stage header-only Rewrite rule for an SSE endpoint and call it from a real client: the rewritten headers arrive immediately and `event:` / `data:` events still arrive incrementally.
2. Create a response-stage body field rewrite (for example changing `$.token`): each JSON event reaches the client rewritten as upstream flushes it, while non-JSON events stay unchanged. If upstream compresses the SSE stream, the response waits for upstream to finish, rewrites per event, and returns plain SSE.
3. Match a response-stage Script or Breakpoint: the SSE response waits for upstream to complete before processing and returning.
4. Open the session: streamed body capture stops at 20 MiB. Breaking the upstream after headers interrupts the client stream and records an upstream failure.
5. When upstream sends trailers, an HTTP/2 client or an HTTP/1.1 client with `TE: trailers` receives the legal trailers and the session Trailers tab shows them; after a body rewrite, digest-type trailers are gone.
6. On Throttling, generate hits in two workspaces and switch between them: the Hits / Drops / Delay pills show the same process-wide cumulative values, matching the note under the stats.
7. With a bidirectional synthetic gRPC service where the client sends its next message only after receiving a reply, both directions arrive frame by frame before the client half-closes. Pausing, selecting, and filtering the live timeline does not affect forwarding, and the stored terminal session switches to offline Protobuf decoding.
8. Match a gRPC response with a body field rewrite or response Script: the response waits for completion and uses the buffered path; the live timeline must not present buffered bytes as incrementally arrived frames.

## Uploads larger than 20 MiB

Capture and forwarding now have separate limits. A request body larger than **20 MiB** is still forwarded to upstream **in full** when the request does not need its complete body in the proxy pipeline:

- Requests with `Content-Length` over 20 MiB start streaming to upstream immediately; ordinary chunked or unknown-length uploads are read up to 20 MiB first, then handed off to streaming. Upstream receives every byte. A gRPC request allowed by the streaming gate is the exception: it is not subject to the 20 MiB prefetch threshold and streams from its first byte under the gate above.
- The session captures only the **first 20 MiB** of the request body. The inspector shows **Truncated**; for a complete upload `sizeBytes` reflects the full client body size, while an incomplete upload (timeout, disconnect or early upstream response) keeps the bytes actually read — or the declared `Content-Length` when upstream responds before any of the body was read. The captured prefix is what would be exported; Repeat refuses a truncated request body.
- Any matching **request-stage** Rewrite, Map Local, request Script, Breakpoint or request Throttle rule still requires the complete body: such an upload keeps the buffered path and over-20 MiB requests are rejected with **413** and an explanatory message. A matching **response-stage Script** also needs the complete request body and takes the same buffered/413 path. WebSocket upgrades likewise stay buffered.
- **A pure Map Remote hit** is checked against the mapped target first for request Scripts, response-stage Scripts, request Breakpoints, and request-stage Throttling. Only when none match does the upload stream in full to the mapped target (the map runs once and the original target receives nothing), still capturing only the first 20 MiB. If the mapped target matches any of those rules, or the candidate Map Remote target cannot be built, an upload over 20 MiB keeps the buffered path and returns **413**; a small request with an invalid map target still keeps the failed trace and forwards to the original address. A failed connection to a valid mapped target uses the normal upstream-failure handling and never falls back to the original address.
- An ordinary streaming upload that stalls past the client body-read timeout (120 seconds by default) returns **408** and records the bytes already forwarded; streaming gRPC uses the shared `GrpcIdle` bidirectional budget. A client disconnect is recorded as `client_closed`; upstream failures keep the normal error status/session semantics.
- If upstream responds before the upload body finishes, only bytes already forwarded are captured (or zero bytes with the declared size when nothing was read yet) and the session is marked incomplete/truncated.

This does not change response capture: buffered responses still truncate at 20 MiB, and streamed SSE and gRPC responses both capture their first 20 MiB as described above.
