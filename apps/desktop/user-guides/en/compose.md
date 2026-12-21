# Compose Guide

Compose is AIProxy's built-in HTTP and gRPC request tool. The HTTP side is like a streamlined Postman; switch the protocol selector at the top to **gRPC** to send unary, server-streaming, client-streaming, and bidirectional calls and inspect each message as it arrives.

## What it's for

Both HTTP and gRPC modes **connect directly to the target server** and **do not go through the proxy rules** — meaning [DNS mapping](./dns-mapping.md), [Rewrite](./rewrite-rules.md), [mapping](./map-rules.md), [scripts](./script-rules.md), [breakpoints](./breakpoints.md), and [throttling](./throttling.md) don't apply. They fit verifying an endpoint's real response directly, not testing the proxy chain.

> To test "what a request looks like after going through proxy rules", use the normal capture flow — not Compose.

## Where to find it

1. Click **Compose** in the left nav

The top of the page has an **HTTP / gRPC** protocol selector. HTTP mode is split top/bottom with the request editor above the response preview and a draggable divider; gRPC mode uses side-by-side request and response panels.

The HTTP toolbar offers:

- **Environment selector**: pick the active environment; its `{{var}}` variables are substituted when the request is sent. The gear icon opens environment management
- **Import cURL**: paste a cURL command containing an `http(s)` URL to convert it into a request
- **Save to Collection**: save the current draft as a collection entry
- **Copy cURL**: generate a cURL command from the current request

You can also right-click a request in [Sessions](./sessions.md) → **Repeat** to jump to Compose with that request's params auto-filled.

## Build a request

### Method & URL

- **HTTP method**: GET / POST / PUT / PATCH / DELETE / HEAD / OPTIONS (default GET)
- **URL box**: enter a full URL; press **Enter** in the URL box to send directly

### Headers

Edit request headers as a key/value table; add/remove rows dynamically.

### Query params

Query params are auto-parsed from the current URL into a key/value table; edits are written back to the URL.

### Body

Pick a body type via the toggle at the top:

| Type | Description |
|---|---|
| none | No body |
| form-data | `multipart/form-data`; text fields edit as key/value pairs, files attach via **Attach file** (boundary and Content-Type generated automatically on send) |
| x-www-form-urlencoded | URL-encoded form, edited as key/value pairs |
| raw | Raw text body |

Hover over a body type to see its description and protocol identifier (`multipart/form-data` or `application/x-www-form-urlencoded`). Multipart forms support both text fields and file attachments.

In the Chinese interface the tabs are **请求头 / 请求体 / 查询参数**, and body types are **无 / 多部分表单 / URL 编码表单 / 原始内容**. HTTP methods, header names and values, URLs, and code remain unchanged.

Selecting **none** sends no request body. This differs from “No request body captured” in the session inspector, which reports missing captured content.

## gRPC requests

Select **gRPC** at the top of the page:

1. **Choose a type definition**: pick an imported descriptor set and RPC method. The method shows **Unary / Server streaming / Client streaming / Bidirectional streaming** plus its input and output message types. If nothing is imported, click **Import descriptor set** for `.pb` / `.protoset` or **Import .proto source** to compile a local root `.proto` file (the same global descriptor library used by the Protobuf Inspector; `.proto` imports must stay under the root file's directory — see the [Protobuf / gRPC guide](./protobuf-grpc.md#1-prepare-and-import-a-descriptor-set)).
2. **Enter the server URL**: use the origin only, for example `https://localhost:50051` or `http://localhost:50051`. `http://` uses cleartext HTTP/2 (h2c prior knowledge); `https://` uses TLS + HTTP/2 with certificate and hostname verification. There is currently no skip-verify or custom-CA option, and redirects or HTTP/1.1 fallback are not performed.
3. **Optional metadata**: add custom headers in the **Metadata** table. Values for `-bin` names use standard Base64. Protocol headers such as `Content-Type`, `TE`, `grpc-encoding`, and `grpc-timeout` are managed by the client; trying to set them as custom metadata is rejected.
4. **Edit the message**: **Message (Protobuf JSON)** follows canonical Protobuf JSON, for example `{"message":"hello"}`. Unknown fields or type mismatches are rejected locally with an error. JSON input is capped at **8 MiB** and each protobuf message at **4 MiB**. For client and bidirectional streams, clear the editor and click **Start call** to connect first. Use **Send message** when ready. Leaving `{}` in the editor sends one empty message. Unary and server-streaming calls require an initial message.
5. **Start the call**: click **Start call**. Unary and server-streaming RPCs send the first message and immediately close the client request half; client-streaming and bidirectional RPCs keep the request side open. Response `grpc-encoding: gzip` is decompressed automatically; outbound requests are uncompressed by default.
6. **Send more / finish**: for client-streaming and bidirectional calls, click **Send message** to send more messages (the editor clears to `{}` on success and keeps the draft on failure). **End requests** closes only the request half; the server can still send responses. **Cancel call** immediately cancels the whole call and releases the connection.
7. **Inspect the result**: the right panel shows response headers, ordered request/response messages (direction, index, relative elapsed time, byte size, decoded JSON), trailers, and final status. A single response message that fails to decode only shows an error on that message and does not stop the RPC. Success without a response message, non-zero gRPC status, cancellation, and local connection/TLS/timeout errors are shown distinctly.

The panel shows up to 256 response headers and 256 trailers. A notice appears when entries are omitted. You can still see the final status and start another call.

Binary error details appear as Base64 in the `grpc-status-details-bin` trailer and count toward the 256-entry limit. If the transport exits unexpectedly, the call shows a failure and frees its slot.

`{{var}}` environment variables are substituted in the server URL, metadata names/values, and the Protobuf JSON. The gRPC mode does not write the Sessions list and does not enter capture, HAR, Compare, MCP, or AI; saving to Collections and cURL import/export are not supported yet. Up to **16** calls can be starting or active, each with up to **32** outbound messages queued. The live view keeps up to **1024** events per call. Message history also has a **16 MiB** budget, counting the larger of each Protobuf payload and its formatted text in bytes. When either limit is reached, the view reports how many older messages it omitted. It keeps the headers, final status and newest message even if that message alone exceeds the budget. Response-header wait defaults to 120 seconds and response-stream idle wait to 10 minutes; there is currently no per-call deadline input. Leaving Compose, switching back to HTTP, or unmounting this panel cancels calls that are starting or active. gRPC definitions support `.pb` / `.protoset` plus local root `.proto` file compilation; server reflection, `.proto` editing/syncing, and custom include roots are not available yet.

**raw** mode picks a language (which sets the Content-Type):

| Language | Content-Type |
|---|---|
| Text | `text/plain` |
| JSON | `application/json` |
| XML | `application/xml` |
| HTML | `text/html` |
| JavaScript | `application/javascript` |

> Attachments can only be picked from system-allowed folders (Downloads, Pictures, Videos, Desktop or Documents). Files are read from disk at send time. A cURL command containing file parts (`-F name=@file`) can't be imported as-is — strip those parts to import, then re-attach the files by hand. Environment variables substitute field names and values, but never the attachment file token.

## Send & response

Click **Send** (disabled when the URL is empty or a request is in flight). The response area reuses the same inspector as Sessions, offering:

- **Overview**: status code, duration, size, client/server connection info
- **Headers**: response headers
- **JSON / JSON Text**: tree or text JSON (searchable)
- **Raw / Text**: raw or plain-text response
- **Preview**: inline preview for images and other media
- **Timing**: per-stage durations

Request failures show an error.

## Relationship with Sessions

HTTP requests are **inserted into the Sessions list as sessions**, so you can revisit, search, and [compare](./session-compare.md) them like any captured traffic. gRPC calls are local direct test calls and are **not written into Sessions**; their results stay only in the current Compose view. For offline field evidence, capture real client traffic through the proxy and confirm the type in the session Inspector.

## Current limits

- **Does not go through proxy rules** (direct connection)
- **No standalone request history** (persistence goes through [Collections](./collections-and-environments.md))
- Bodies are truncated past **20 MB**
- Binary/non-text bodies loaded from Sessions are **read-only** here and are sent from the original bytes (a `bodyBase64` whose decoded size exceeds **64 MB** is rejected with `INVALID_INPUT`); this version does not offer hex/text editing or binary cURL export for them
- gRPC mode is desktop-only and targets HTTP/2 gRPC only (no gRPC-Web or HTTP/1.1 targets). It does not persist request history or write to Sessions / Collections / MCP / exports. Descriptor input supports `.pb` / `.protoset` and local root `.proto` compilation (imports must stay under the root file's directory); server reflection and `.proto` editing/syncing are not implemented yet.

## FAQ

### Q: Why didn't my Rewrite / DNS mapping apply to a Compose request?

Compose is a direct connection that intentionally bypasses the proxy rules. To test proxy-rule effects, browse / use the client through the system proxy and capture normally.

### Q: Do Compose requests show up in Sessions?

In HTTP mode, yes: each send is inserted as a session for later inspection and comparison. In gRPC mode, no: calls only appear in the current Compose response panel.

### Q: How do I send a request with environment variables?

Pick an environment in the Compose toolbar; `{{var}}` occurrences in the URL, headers, raw body, and form fields are substituted at send time. When the active environment and globals define the same name, the active environment wins.

### Q: How do I quickly resend a captured request?

Right-click the request in Sessions or use the Inspector summary's **Repeat** action; it loads into Compose for editing and resending. Only one Repeat per source session runs at a time, so the action is disabled while the first request is in flight. A captured request whose body was truncated past 20 MB cannot be repeated. Text bodies load as editable text; binary/non-text bodies load read-only with their original bytes intact (stale `Content-Encoding` and length headers are dropped before sending).

### Q: Can I save a crafted request for reuse?

Yes for HTTP — click **Save to Collection** in the toolbar to save the current draft to a [collection](./collections-and-environments.md). You can also right-click a captured request in Sessions → **Save to Collection**, then call it from the collection anytime.

gRPC mode does not participate in Collections saving yet; define the method and JSON through a descriptor set, then start the call again from Compose's gRPC mode.
