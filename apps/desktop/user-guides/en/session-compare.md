# Session Compare Guide

Compare lets you diff two requests or two groups of requests side by side, to quickly spot differences in params, headers, body, response, or calling behavior — and can generate an AI summary of the diff.

## Two compare modes

| Mode | What's compared | Focus |
|---|---|---|
| **Request Compare** | Two individual requests | Differences in params, headers, body, response, timing |
| **Session Compare** | Two groups of requests (session containers) | Request frequency, call counts, endpoint coverage, call order |

## Where to find it

1. Click **Compare** in the left nav

The page has the diff workbench on the left and a fixed-width **AI Summary** panel on the right (its header shows the configured model name).

> You can also use right-click **Set as Compare Base** / **Compare with Base** in [Sessions](./sessions.md) to quickly send requests into Request Compare.

## Request Compare

### Pick two requests

Use the **Left Request / Right Request** dropdowns to pick one session each from the captured set. Picking the same request (or the same container) on both sides shows a "Choose two different sessions" warning instead of a diff. Selections sync to URL params, so you can share or save a compare state.

### Diff dimensions

Selected requests are diffed item by item:

| Dimension | Content |
|---|---|
| Summary | Method, URL, status, duration, size, protocol, MIME |
| Query | URL query-param differences |
| Request Headers | Request-header differences |
| Request Body | Request-body differences |
| Response Headers | Response-header differences |
| Response Body | Response-body differences |
| Timing | DNS / connect / TLS / send / wait / read per-stage durations |

Each dimension shows a count above (added / removed / changed / unchanged) and the left/right values of each difference below. Hover over a field path longer than three lines to see the full path.

### Body diff

- The body is collapsed by default; click **Compute body diff** to expand
- JSON goes through **semantic diff** (recursive compare by field path, marking added / removed / changed)
- Non-JSON content goes through **line-level text diff**
- If the two bodies' combined text exceeds 256,000 chars, the detailed diff is skipped entirely with a notice; when it does compute, display is capped at the first 240 entries

### Protobuf / gRPC body differences

Protobuf, gRPC, and gRPC-Web sessions can be compared field by field, but only through bindings for **completed sessions whose type has been confirmed in the session Inspector**. Unconfirmed candidate previews, arguments that disagree with the binding, and unfinished sessions are not field evidence. If no type is confirmed yet, go back to the session's **Protobuf** tab and complete [session-level type confirmation](./protobuf-grpc.md).

- **Semantic comparison after typed projection**: both sides go through the type-aware projection before comparison. Opaque fields such as `bytes` and `google.protobuf.Any` keep only type/length markers, dynamic keys such as map keys are masked, and sensitive strings and status messages are redacted.
- **"No visible field differences" is not complete equality**: the default result distinguishes `visibleFieldsEqual` (whether visible fields agree) from complete equality. Omitted or masked fields are listed in `omittedFields`; equal visible fields do not mean those masked values are equal, nor that the business meaning is the same.
- **Schema differences are reported separately**: `schemaComparison` checks the bound descriptor SHA-256, message type, descriptor set, and RPC method on both sides. Even when projected fields look identical, a schema difference is shown explicitly.
- **Partial results are display-only**: if either side's body coverage is incomplete (`captureTruncated`, `decodeLimit`, `outputTruncated`, `httpLayerUnresolved`, `decodeErrorFrames`, `unknownFields`, or `bodyUnavailable` — for example a body truncated past the 20 MB capture cap, exhausted decode/output budget, a descriptor missing fields from a newer message, or unprovable outer encoding), the result is marked `partial` with reasons and uncompared frame indexes. You can inspect decoded differences, but they are not a complete diff and cannot prove a field is absent. Complete comparison is reported only when both sides have complete `bodyCoverage`.
- **gRPC termination is shown separately**: responses also show whether termination evidence is trustworthy — a `valid` non-zero status means RPC failure; `absent` means status unknown; `invalid` / `conflicting` mean the termination structure is invalid or its sources disagree, and are never shown as success. Termination is "not applicable" for requests and raw Protobuf and does not block their body coverage display.
- **AI diff summary**: the AI summary uses the same default projection and coverage markers and never sends Hex previews, raw `grpc-message`, `grpc-status-details-bin`, or unredacted raw values. With **Include body content in AI payload** off, neither the AI preview nor the payload contains decoded values, `frames[i]` field paths, or body-derived status text, even if the Protobuf tab was viewed earlier. Use an explicit raw read (MCP `raw` mode, requires `readRawBodies`) when real field values are needed; do not put them in AI payloads.

## Session Compare

### Pick two groups

Use the **Left Session / Right Session** dropdowns to pick a **session container** each (create them on the Sessions page via "New Session Container"). Optionally select specific domains to filter further.

### Diff dimensions

| Dimension | Content |
|---|---|
| Overview | Total requests, success/failure counts, domain count, total bytes, status distribution, duration stats |
| Domains | Per-domain request count, share, delta |
| Endpoints | Per-endpoint call count, avg duration, status distribution, change type |
| Timeline | Per-time-bucket request distribution on both sides |
| Sequence | Endpoint call-order comparison, added/missing endpoints, duplicate-call stats |

Good for questions like "did these two operations differ in endpoints, order, or frequency".

## AI diff summary

The right **AI Summary** panel can send the current diff to an AI for a Markdown summary.

### Prerequisite

Configure an **OpenAI-compatible** model in **Settings**:

- API Key
- Base URL
- Model name
- (optional) Temperature, timeout

When unconfigured, the panel prompts and offers a **Configure AI Model** button that jumps straight to the **AI** section in Settings.

### Usage

1. Pick compare objects and wait for the diff to compute
2. Click **Generate Summary**
3. The generated Markdown summary renders in the panel

### Privacy & redaction

- Click **Preview AI Payload** before sending to review the full input JSON
- Sensitive fields (token, password, etc.) are auto-redacted
- URLs are redacted too: sensitive query values (`?token=`, `?access_token=`, `?code=`, `?signature=`, `?sig=`, `X-Amz-Signature`, …) and `user:password@host` credentials are replaced with `[REDACTED]`, while every other parameter and its encoding is left untouched
- Whether to include body content in the AI input is controlled by a toggle; redaction happens locally before upload

## FAQ

### Q: The AI-summary button is grayed out?

You need to configure an AI model in Settings (API Key / Base URL / model) first, and wait for the diff to finish computing.

### Q: Why is the body collapsed by default in Request Compare?

Body diff is heavier, so it's collapsed to speed up the first render. Click **Compute body diff** when you need it.

### Q: I can't pick containers in Session Compare?

You need at least two containers created on the Sessions page via **New Session Container**, with each scenario's traffic captured into its own container.

### Q: The body diff is incomplete for large bodies?

When the two bodies' combined text exceeds 256,000 chars the detailed diff is skipped with a message showing the actual size; computed diffs show at most the first 240 entries. For a full compare, reduce the request body size or focus on key fields.

### Q: Why are no field differences shown for a Protobuf / gRPC session?

Protobuf comparison only consumes confirmed type bindings of completed sessions. First import a descriptor set in the **Protobuf** tab of the [session Inspector](./sessions.md) and confirm each direction of the session (one confirmation for the request and one for the response); unconfirmed candidates do not take part in Compare field matching. See the [Protobuf / gRPC decoding guide](./protobuf-grpc.md) for the full rules.

### Q: Does "no visible field differences" mean both sides are identical?

Not necessarily. The default view applies type-aware projection to `bytes`, `Any`, dynamic map keys, and so on; omitted or masked fields are listed in `omittedFields`, so the accurate wording is "no visible field differences", not raw equality. If the two sides bind different schemas, the schema difference is shown separately even when projected JSON is identical.

### Q: Can I share a compare state?

Yes. The compare mode plus Request Compare's left/right selections sync to URL params (`mode`, `left`, `right`, scopes and domain filters included); copying the current URL reproduces the same compare config.

## Localized interface terminology

The Chinese interface localizes section titles, change types, metadata labels, body availability, and truncation messages. Actual header names, query keys, JSON paths, captured values, and AI payload field names remain unchanged. Switching the display language updates the current comparison.
