# Sessions Guide

Sessions is AIProxy's core page: every HTTP / HTTPS / WebSocket flow that goes through the proxy shows up here, auto-grouped by host and path. You can inspect, filter, search, compare, and export them in real time.

## Where to find it

1. Open AIProxy
2. Click **Sessions** in the left nav (the home page, route `/`)

The page has two panes: the session browser (tree list + filters) on the left, and the inspector workspace for the selected session on the right.

While the proxy is running, the Sessions top bar shows **Recording** and the elapsed recording time. If the proxy is running with the system proxy off, the status bar warns that only traffic explicitly pointed at the proxy port will be captured; turn on the system proxy when applications should be routed automatically.

## Test timelines (MCP)

Test timelines are MCP-only; the desktop UI has no entry point. An MCP client with `controlCapture` can call `create_test_timeline` to name a run such as `FP US deeplink`, call `mark_test_case` before each action (for example `TMT / cold start`), and use `caseId`, `launch`, `app`, and `note` to record the case, cold/warm launch, and a note. Call `finish_test_timeline` after the last case.

An MCP client with `readSessions` can call `list_test_timelines`, `list_test_case_markers`, and `list_test_case_requests` to see requests that started in each marker window. The request list contains summaries only; to read body fields such as `event`, `deeplink`, and `deeplink_source`, pass the returned session ids to `get_session_fields`. Other apps and background traffic captured during that time can appear in the results. Timelines are cleared with session storage and do not survive an app restart.

## Session containers

The page supports multiple **session container** tabs. Each container keeps its own session set and filter state, so you can separate different scenarios (e.g. "Login flow", "Checkout debugging").

- Use the **New Session Container** button at the top to add a container
- The ✕ on the active tab closes the current container (the ✕ appears once more than one container exists); you can't close a background tab directly — switch to it first

> Containers are also the unit of [session comparison](./session-compare.md): you can diff two containers to compare their calling behavior.

## Session browser

### Grouping

Sessions are grouped first by **Host**, then expanded into a tree by **Path**. This keeps hundreds of requests navigable by site.

- Requests not belonging to any focused host go into the **Unfocused** group
- Requests with a missing hostname show as `<unknown>`

### Per-row display

Each row shows:

- **HTTP method** (GET / POST / …)
- **Path** (with the query suffix)
- **Resource-type icon**: auto-detected from the response, e.g. JSON, JavaScript, CSS, HTML, image, text, WebSocket, file — color-coded
- **Status**: "Pending" while in flight, the status code once complete; cancelled requests, HTTP errors, and connection failures use distinct indicators. DNS failures, refused connections, and TLS handshake failures that never produced an HTTP response remain visible as **Connection failed** instead of spinning forever.

### Encrypted (undecrypted hosts)

When SSL decryption is on and the Include allowlist narrows what is decrypted, hosts that match no enabled Include rule are relayed blind. So those hosts are not hidden by the allowlist, the session tree adds an **Encrypted** group after normal hosts and **Unfocused**:

- The group is collapsed by default; the number in its title is the visible `host:port` count, and the group disappears when nothing is visible
- Only tunnels from the active workspace are shown; switching workspaces does not mix their statistics
- Each entry aggregates by `host:port` (different ports stay on separate rows) and shows a lock icon meaning the connection was not TLS-decrypted. It appears as soon as the first connection is established, not when the tunnel ends
- Selecting an entry replaces the right side with the **Encrypted Tunnel Overview**: why it was not decrypted, total / completed / active / failed / interrupted connections, start and last-activity times, timespan, average connect time, and sent / received / combined traffic. It never shows headers, bodies, or request paths inside the tunnel
- Right-click an entry for **Add to Include list**, **Copy Host**, or **Ignore Host**. Adding to Include only affects new connections; existing Encrypted statistics stay so you do not mistake old traffic for decrypted traffic
- Only Include misses are listed. Hosts covered by Exclude, disabled through per-host "Disable SSL Decryption", or captured with global SSL decryption off do not appear here
- Encrypted records live only for the current app run and are cleared with **Clear Session**. Connections still open when the proxy stops are marked **Interrupted** with their forwarded bytes preserved

### Multi-select & keyboard navigation

`Tab` enters the session tree once; `↑`/`↓` and `Home`/`End` move the active row through all visible rows, including host groups, path folders, the Encrypted group, and session rows. `Enter`/`Space` toggles an expandable group/folder or opens the active session; `←`/`→` collapse/expand a row or move to its parent/first child. Moving onto a session selects it; `Esc` clears selection. `Ctrl/Cmd`+click adds a session to multi-select and `Shift`+click selects a visual range. With rows selected, a batch bar appears offering Export (HAR), Save responses, Delete (with confirmation), and Clear. Selection applies to the sessions visible under the current filter.

### Filter & search

- **Search box** (below the tree): matches any field — URL / host, path, method, status code, MIME type, protocol
- **Failure lookup**: use status codes and keywords in this page for a quick search. Through [Agent Access](./agent-access.md), the Agent can additionally filter with `failedOnly`, `failureKind`, and `failureOrigin` for connection, TLS, timeout, and upstream failures
- **Focus / Ignore chips**: focused and ignored hosts render as removable chips above the list (an active throttle as a warning chip); a category with many hosts collapses into one summary chip whose popover lists each host individually
- **Throttled / All Sessions**: toggle at the top to show only requests affected by [throttling](./throttling.md)
- **Clear Session**: clears all sessions in the current container. The list empties immediately, Insights resets to zero/empty, and any earlier in-flight list response is discarded so cleared rows cannot reappear. Database rows and large body files finish deleting in the background right after, so the UI responds instantly no matter how many sessions are stored. Disk usage may stay elevated briefly until that finishes, and the next launch resumes cleanup of any temporary directory left behind. Tick "clear without asking again" in the confirm dialog to skip it from then on (re-enable the confirmation in Settings → Notifications & confirmations)

### Focus & ignore

Right-click a host group or a single request to:

- **Add Focus / Remove Focus**: pin a host as a "focused" host to look at it alone
- **Ignore / Stop Ignoring**: silence a host (e.g. noisy analytics) so it no longer appears

## Inspector workspace

With a session selected, the right side splits into **Request** and **Response** areas. `Ctrl/Cmd + F` opens a per-pane search bar (match case / whole word / regular expression) over request/response content.

### Request tabs

| Tab | Content |
|---|---|
| Query | URL query parameters as key/value pairs |
| Form | Form fields (when a form is detected) |
| Body | Request body, searchable |
| Headers | Request headers as key/value pairs |
| Raw | Raw HTTP request text |
| Protobuf | Shown only for Protobuf / gRPC sessions: in-flight gRPC / gRPC-Web sessions show a live frame timeline with direction filters, pause, and per-frame hex/decoded previews; completed sessions show session-level type confirmation, offline decoded fields, gRPC termination status, and coverage. See the [Protobuf / gRPC decoding guide](./protobuf-grpc.md) |

### Response tabs

Tabs appear dynamically based on the response type:

| Tab | Content |
|---|---|
| Overview | Status code, failure origin and details, Content-Type, client address, timing, size, connection info, a timing waterfall |
| Headers | Response headers |
| JSON | Tree viewer (collapsible, searchable) |
| JSON Text | Pretty-printed JSON text, searchable |
| Text | Plain text, searchable |
| Raw | Raw response text |
| Preview | Inline preview for images and other media |
| Messages | WebSocket message inspector (see the [WebSocket guide](./websocket-inspector.md)) |
| Automation | Trace of matched [Rewrite](./rewrite-rules.md) / [script](./script-rules.md) / [throttle](./throttling.md) rules |
| Trailers | HTTP response trailers such as `grpc-status` (when present). HTTP/2 forwards them directly; HTTP/1.1 forwards them only when the client sent `TE: trailers` and upstream declared `Trailer`, otherwise they remain capture-only. Illegal fields and stale integrity/signature fields after a body rewrite are removed |
| Protobuf | Shown only for Protobuf / gRPC responses: an in-flight gRPC / gRPC-Web response shows a live frame timeline with pause, direction filters, and explicit single-frame previews (always marked as unconfirmed candidates). Offline field decoding applies only after the session is stored as completed and its message type is confirmed at session level; unconfirmed candidates are clearly marked. See the [Protobuf / gRPC decoding guide](./protobuf-grpc.md) |

Timing expands into phases such as connection-pool wait, DNS, connection setup, TLS, send, wait, and download. When an established connection is reused, DNS / connect / TLS may show **Connection reused**. If another request is still dialing the same host, a separate **Connection wait** row accounts for the queue time instead of folding it into DNS or TCP.

For a failed request, the General group in Overview adds two rows: **Failure** shows `origin · kind` (for example `upstream · connect_timeout`), and **Failure Message** shows a length-limited, redacted explanation. The proxy records the origin and kind when the failure occurs; historical sessions do not receive invented reasons. If both rows are absent, the session was not marked as failed.

### Body size limit

A single captured body (request or response) keeps the first **20 MB** and is marked truncated past that (both the list and the inspector warn you). Uploads larger than 20 MB are still forwarded to upstream in full unless a matching request-stage rule (or a response-stage Script) needs the complete request body; in that buffered case an over-limit upload is rejected with 413 and an explanatory message. See [Large uploads](./streaming-and-workspace-scope.md#uploads-larger-than-20-mib) for the exact gate. When a JSON payload is too large for the tree view, switch to **JSON Text** or **Raw**.

Large bodies and raw messages load on demand when you switch to their tab. If that load fails, the inspector shows a notice with a **Retry** action instead of retrying in the background forever; the state resets when you switch sessions.

### Session retention limit

A single run keeps at most **15,000** sessions. Past that, the oldest sessions on unfocused hosts are reclaimed automatically: they leave the list and their database rows and body files are deleted with them, so Insights, search, and disk usage always match the list. Sessions themselves are not kept across launches — reopening AIProxy clears the previous run's captures. Export to HAR or save a response when you need to keep a request for longer.

## Right-click actions

Right-clicking a session offers actions grouped roughly as:

- **Copy**: Copy URL / Copy Request / Copy cURL (base64-only binary bodies have no safe text form, so the command is prefixed with a `# binary request body omitted` comment) / Copy Response
- **Compare**: Set as Compare Base / Compare with Base — for [session comparison](./session-compare.md)
- **Save / Export**: Save Response (writes textual bodies; sessions with binary or empty bodies prompt you to use "Save Response Files" or HAR export instead, and batch saves report the skipped count), Export Request, Save to [Collection](./collections-and-environments.md)
- **Request actions**: Compose (load into [Compose](./compose.md)), Repeat, Save to Collection, Export Request
- **Create rule**: Rewrite / Throttling Rule / Map Local are pre-filled from the request; **Breakpoints…** opens the Breakpoint tab without seeding a rule
- **SSL decryption**: Enable/Disable SSL Decryption for this host — an excluded host is relayed blind (no MITM); a running proxy restarts to apply
- **Host management**: Add/Remove Focus, Ignore/Stop Ignoring
- **Clear others**: keep only the current session

Copy actions show **Copied** only after the system/browser clipboard actually accepts the write. If the clipboard API is unavailable or permission is denied, AIProxy shows **Copy failed** instead.

**Repeat** sends one request per source session at a time: while a Repeat is in flight, the Repeat button and context-menu item are disabled, so a double-click cannot send a non-idempotent request twice. A request captured with a truncated body (over 20 MB) cannot be repeated. Text bodies repeat as text; binary/non-text bodies are resent from the original captured bytes with `Content-Encoding` and stale length headers removed. Loading such a binary body into Compose opens it read-only and sends the same bytes unchanged.

Right-clicking a host group also lets you **Copy Host URL** (the protocol + host + explicit port, without the path or query string), **Export Host**, or Focus / Ignore that host. Path folder nodes offer **Save All Files…** (see [Import & export](#import--export)).

Right-clicking an Encrypted entry offers **Add to Include list**, **Copy Host** (without the port), and **Ignore Host / Stop Ignoring Host**. Adding to Include saves the workspace and restarts the proxy; if the host matches an enabled Exclude rule, the change is refused with a prompt to remove it from Exclude first.

## Import & export

AIProxy supports the **HAR** format:

- **Export**: choose a scope — All Sessions / Filtered Sessions / Selected Domain / Selected Session — and export a `.har` file. The export dialog also has an **off-by-default** "Include decoded Protobuf results" option: when explicitly enabled, completed sessions with confirmed bindings get an additional `_aiproxy.protobuf` decode extension in their HAR entries while the original bodies stay unchanged. Enabling it adds sensitive content; see the [Protobuf / gRPC decoding guide](./protobuf-grpc.md)
- **Import**: load a HAR file into the current workspace to keep viewing, filtering, and re-exporting

HAR export loads details batch by batch without filling the query cache, using only one text or base64 representation per body, and writes compact JSON. Each exported body has a **20 MB** budget: bodies past that (or already capture-truncated) are cut on a safe text/base64 boundary and marked with a HAR `comment`; a captured binary body is exported from its base64 representation, not from a lossy text conversion.

At most **100 imported sessions** are kept in memory for the AIProxy process (shared across workspaces, not counted per workspace). When a new import pushes the total past that cap, the oldest imported sessions are evicted from the list, selection, detail cache, and Insights. Importing also invalidates an in-flight list refresh so a pre-import snapshot cannot overwrite the newly imported rows.

Binary bodies (images, fonts, archives) are exported with the HAR-standard `encoding: "base64"`, so they round-trip through this app or another HAR tool byte-for-byte; text bodies stay readable. Imported body sizes are counted in UTF-8 bytes / decoded bytes; a single body over the **64 MB** import budget is rejected with the offending entry number, and a malformed request URL is reported the same way.

### Save captured files to disk

Right-click any path-folder node or host group → **Save All Files…**: choose how name conflicts are handled ("keep only the last request" vs "save every request", suffixed `name (1).ext`), pick a target folder, and response bodies are written mirroring the URL path below the host — extensions are inferred from MIME when missing; WebSocket and body-less requests are skipped. A snackbar reports saved / skipped / failed counts.

## Performance

The session list uses virtual scrolling (only visible rows render), so even thousands of sessions scroll smoothly. WebSocket messages are kept in memory up to about 10,000 entries and trimmed automatically beyond that.

## FAQ

### Q: Why do some sessions show only "Pending"?

The request has been sent but the response hasn't come back yet (or the connection hung), so the status is "Pending". After about two minutes without a response, a pending row flips to status 504 (Gateway Timeout) so it doesn't stay pending forever. A cancelled request shows "Cancelled".

### Q: What is the difference between "Connection failed" and a normal 4xx / 5xx?

"Connection failed" means no HTTP response was received, for example because DNS failed, the connection was refused, the connect timeout expired, or the TLS handshake failed. The status code is 0 and Overview shows the structured failure reason. A 4xx / 5xx means an upstream response did arrive, so it is an HTTP error rather than a connection-stage failure.

### Q: Can I look at just one endpoint?

Yes. Type a path keyword in the search box, or **Add Focus** on that endpoint's host and narrow further with the filter box. You can also right-click a request to create a targeted rule.

### Q: The body shows as truncated?

A single body is truncated past 20 MB. If a JSON payload is too large to render as a tree, switch to **JSON Text** or **Raw**.

### Q: Do Compose requests show up here?

Yes. Requests sent from [Compose](./compose.md) are inserted into the list as sessions, so you can inspect and compare them like any captured traffic.

### Q: How do I replay a captured request over and over?

Right-click the request → **Save to Collection** (persist it into [Collections](./collections-and-environments.md)), or **Compose** (load it into Compose to resend directly).

## Localized interface terminology

In the Chinese interface, request tabs use 请求头, 请求体, 查询参数, and 原始内容; response tabs use 响应头 and 尾部字段 where applicable. Focus actions use 聚焦此域名 / 取消聚焦, and ignore actions use 忽略此域名 / 取消忽略. Actual header names, field values, URLs, and code stay unchanged.
