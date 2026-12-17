# Streaming Responses & Workspace Scope

This guide explains two runtime boundaries in this version: which responses are forwarded event-by-event, and which workspace the Rules and Throttling pages act on.

## Workspace scope for rules and throttling

- Rule lists (Rewrite, Map, DNS, Script, Throttling) and import/export follow the **active capture workspace** reported by proxy status. While that status is still loading, the UI falls back to `default`.
- These pages have no workspace-switch control in this version. The active workspace changes when an Agent or another client loads a workspace through the desktop control surface; the proxy status area shows the active workspace.
- Saves, deletes, batch deletes, reorders, imports and exports all follow that workspace. Imported rules get fresh ids, arrive **disabled**, and are written to the workspace that was active **when the import preview opened**; switching workspace while the preview is open does not retarget the import.
- Changing the active workspace remounts the rule and throttling editors; workspace-scoped drafts and selections (including open delete confirmations and the 15-minute temporary-enable timer) are reset, and a dismissible notice at the top of the page announces the reset. Breakpoint rules are workspace-independent, so the breakpoint tab does not remount on a switch and an in-progress breakpoint draft is preserved.
- Throttle profile ids are global. A cross-workspace import gives every profile that does not already exist in the target workspace a fresh id and remaps imported throttle rules to it; profiles already in the target workspace are kept and are not overwritten.
- If you import only throttle rules (profiles unchecked), a rule is imported only when its profile already exists in the target workspace. Rules whose profile is neither imported nor present in the target workspace are skipped and counted as failed. If an imported profile fails to save, rules that depend on it are skipped too.

### Runtime counters are process-wide

The **Hits**, **Drops**, and **Delay** pills on the Throttling page are cumulative counters for the entire proxy process, across **all workspaces**, since the proxy started. They are not per-workspace totals and do not change when you switch workspaces; one global cache entry backs them. Use captured sessions / Throttling traces when you need to attribute individual hits to a workspace or rule.

## When SSE responses stream

Only responses with `Content-Type: text/event-stream` can use the live streaming path. A response streams only when:

- it is not a response to `HEAD` and its status is not 1xx, 204, or 304;
- no **response-stage** Rewrite, Script, Breakpoint, or Throttling rule applies to it.

Request-stage rules can still apply — their request changes happen before the upstream call. If any response-stage rule may apply, the response is fully buffered first; the rules then run and the final response is sent. That buffering includes response-stage body rewrite, script, throttling, and breakpoint rules. Other streaming media types (NDJSON, long polling, gRPC, and large file downloads) do not use this streaming path and stay on the buffered/spooled path.

### During a stream

- Response headers, data frames, and trailers are forwarded as upstream flushes them, so the client can receive events while the upstream request is still open.
- Session capture keeps only the first **20 MiB** of the streamed body and keeps counting the total bytes; the session is marked truncated beyond that. Streamed SSE bodies are not written to the response spool.
- The terminal session record is emitted when the stream ends, the upstream fails, or the client disconnects. Once response headers have been sent, an upstream failure cannot be turned into a 502; the client sees an interrupted stream and the session records the upstream error (`upstream_timeout` or `upstream_reset`).
- The idle ceiling is **30 seconds** by default (`ResponseBodyReadIdle`). It applies both to upstream silence and to a client that stops reading. An independent pump task drives every stream, so a client holding the socket open without reading cannot pin the upstream connection or pool lease indefinitely: if the bounded client-side channel is full and no progress occurs for the idle ceiling, the proxy terminates the stream, releases the upstream connection, and records a session failure (`client_write_stalled`). The client body then reports an error when read.
- If the client disconnects, the session is recorded as `client_closed` with the partial captured body.
- Session capture remains bounded and best-effort. Terminal session records go through a byte-budgeted capture queue with a bounded send wait; under sustained overload a terminal record can be dropped with a warning instead of slowing proxy traffic.

## Verify it

1. Create a response-stage Rewrite rule matching an SSE endpoint and call it from a real client: the response arrives only after the upstream completes (buffered path).
2. Disable the rule and call again: each `event:` / `data:` event should appear as upstream flushes it.
3. Open the session: the streamed body capture stops at 20 MiB. Breaking the upstream after headers interrupts the client stream and records an upstream failure.
4. On Throttling, generate hits in two workspaces and switch between them: the Hits / Drops / Delay pills show the same process-wide cumulative values, matching the note under the stats.

## Uploads larger than 20 MiB

Capture and forwarding now have separate limits. A request body larger than **20 MiB** is still forwarded to upstream **in full** when the request does not need its complete body in the proxy pipeline:

- Requests with `Content-Length` over 20 MiB start streaming to upstream immediately; chunked or unknown-length uploads are read up to 20 MiB first, then handed off to streaming. Upstream receives every byte.
- The session captures only the **first 20 MiB** of the request body. The inspector shows **Truncated**; for a complete upload `sizeBytes` reflects the full client body size, while an incomplete upload (timeout, disconnect or early upstream response) keeps the bytes actually read — or the declared `Content-Length` when upstream responds before any of the body was read. The captured prefix is what would be exported; Repeat refuses a truncated request body.
- Any matching **request-stage** Rewrite, Map Local, request Script, Breakpoint or request Throttle rule still requires the complete body: such an upload keeps the buffered path and over-20 MiB requests are rejected with **413** and an explanatory message. A matching **response-stage Script** also needs the complete request body and takes the same buffered/413 path. WebSocket upgrades likewise stay buffered.
- A streaming upload that stalls past the client body-read timeout returns **408** and records the bytes already forwarded; a client disconnect is recorded as `client_closed`; upstream failures keep the normal error status/session semantics.
- If upstream responds before the upload body finishes, only bytes already forwarded are captured (or zero bytes with the declared size when nothing was read yet) and the session is marked incomplete/truncated.

This does not change response capture: buffered responses still truncate at 20 MiB and streamed SSE responses capture their first 20 MiB as described above.
