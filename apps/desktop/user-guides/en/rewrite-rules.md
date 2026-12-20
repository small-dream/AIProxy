# Rewrite Rules Guide

## What it does

Rewrite rules let you automatically modify matched HTTP requests or responses as the proxy forwards them. They fit debugging, mocking, temporary environment switching, header tweaks, disabling cache, and replacing response content.

Rewrite is not a text-generation capability — it's an automatic packet-rewriting capability at the proxy layer. Once saved, a rule joins the proxy pipeline immediately.

## Typical uses

- **Add a debug header**: e.g. add `x-debug-mode: true` to requests
- **Switch environments**: redirect matched API requests to a staging upstream
- **Append query params**: e.g. auto-append `env=staging`
- **Disable response caching**: override `Cache-Control`
- **Mock a JSON response**: replace the response body with fixed JSON, or modify/delete specific fields by path
- **Debug CORS / auth issues**: temporarily add/remove headers to locate the cause

## Where to find it

1. Open AIProxy
2. Click **Rules** in the left nav
3. Click the **Rewrite** tab at the top

You can also right-click a request in the Sessions list and choose **Create Rewrite Rule** — AIProxy generates an editable Rewrite draft from the current request.

## Import & export rules

The **Rules** page header has **Export** / **Import** buttons (available on every tab). Export downloads a single `aiproxy-rules-YYYY-MM-DD.json` containing all rule kinds — Rewrite, Map Local / Map Remote, DNS mappings, Script, Breakpoints, and Throttling rules + profiles (`aiproxy.rules` format, version 1). Import opens a native `.json` picker followed by a preview dialog with per-kind checkboxes and counts; imported rules get fresh ids, arrive **disabled**, and land in the **active capture workspace captured when the preview opened** — nothing is overwritten. Cross-workspace imports create fresh throttle-profile ids and remap dependent throttle rules; importing rules without profiles skips rules whose profile is not already present in the target workspace. Switching workspace remounts the editors and discards unsaved drafts. See [Streaming Responses & Workspace Scope](./streaming-and-workspace-scope.md) for the full rules, counters, and SSE boundaries.

## Current capabilities

This version supports:

- Header rewrite: add / override / remove request or response headers
- Query rewrite: add / override / remove request URL query params
- Body rewrite: replace the whole request or response body, or modify/delete specific fields by JSON Path, and set `Content-Type`
- Redirect rewrite: forward a request to another target URL, optionally keeping the original path / query
- Multiple ordered actions per rule: chain Header / Query / Body / Redirect steps that run top to bottom
- URL Pattern, HTTP Method, and Stage matching
- Priority and enable/disable control
- Common templates
- A pre-save rule tester
- A Session Automation tab showing Rewrite hit records with before/after diff

Not yet supported:

- Modifying the response status code
- A dedicated Cookie editor
- Regex capture-and-replace
- Variable templates such as `{{timestamp}}`, `{{uuid}}`
- Header / Query / Body conditional expressions

## Rule workbench

The Rewrite page uses a staged workbench:

- **Templates**: create a rule from a common scenario
- **When**: configure match conditions
- **Then**: configure rewrite actions
- **Test**: verify a hit before saving, using a sample URL, Method, and Stage

### Templates

Built-in templates:

- **Debug header**: add a debug header to requests
- **Disable cache**: set response cache headers
- **Env query**: append an environment query param
- **Staging redirect**: redirect to a staging upstream
- **Mock JSON**: replace the response with fixed JSON

New users should start from a template, then adjust the URL Pattern, Method, and specific fields.

## Match conditions

| Field | Description | Example |
|---|---|---|
| Rule Name | A name for search and recognition | `API → staging` |
| Enabled | Whether the rule is active | on |
| Priority | Higher wins | `100` |
| URL Pattern | The URL match pattern, interpreted per Match Type | `api.example.com/v1/*` |
| Match Type | How the URL Pattern is matched, default Contains | `Wildcard` |
| HTTP Methods | Match only these methods; empty = all | `GET, POST` |
| Match Stage | Request stage, response stage, or either | `request` |

### URL Pattern rules

Match Type controls how the URL Pattern is compared against the request URL. Four options:

| Match Type | Behavior | Pattern example | Matches `https://api.example.com/v1/users` |
|---|---|---|---|
| **Contains** (default) | URL contains the pattern (substring) | `api.example.com` | ✓ |
| **Wildcard** | `*` matches zero or more characters; a leading segment without `*` must start at the beginning of the URL | `*api.example.com/v1/*` | ✓ |
| **Exact** | URL must equal the pattern | `https://api.example.com/v1/users` | ✓ |
| **Regex** | Pattern is a regular expression | `api\.example\.com/v1/.*` | ✓ |

In Contains mode, an empty value or `*` matches all URLs. In Wildcard mode, an empty value or `*` also matches all URLs.

> Wildcard anchoring: if the **first** segment does not start with `*`, it must appear at the start of the URL; if the **last** segment does not end with `*`, it must appear at the end. To match a host anywhere in the URL, spell it as `*api.example.com/v1/*` — `api.example.com/v1/*` only matches URLs that literally begin with `api.example.com/v1/` (real URLs begin with `https://`, so it never matches).

Examples:

| Match Type | Pattern | Matches |
|---|---|---|
| Contains | `api.example.com` | `https://api.example.com/v1/users` |
| Wildcard (unanchored prefix) | `*api.example.com/v1/*` | `https://api.example.com/v1/users?id=1` |
| Wildcard (anchored at URL start) | `https://api.example.com/*` | only URLs starting with `https://api.example.com/` |
| Wildcard | `*login*` | any URL containing `login` |
| Exact | `https://api.example.com/v1/users` | only that exact URL |
| Regex | `api\..*\.com/v[12]/` | `api.example.com/v1/users`, `api.staging.com/v2/items` |

## Rewrite actions

A rule can chain multiple ordered actions — e.g. set a header, then replace the body, then redirect. Each action appears as a numbered card with its own type dropdown (Header / Query / Body / Redirect) and payload editor; use the arrows on a card to move it up or down and **+ Add action** to append. Actions run strictly top to bottom; rules themselves still run by priority, and later rules see earlier mutations.

If one action fails (e.g. the body isn't valid JSON in Fields mode), the remaining actions still run and each failure shows as an error row in Automation — the rule only fails outright when every action failed. An action whose target doesn't fit the current stage is recorded as skipped.

### Header Rewrite

Can target request or response.

Supports:

- `set`: add or override a header
- `remove`: delete a header

Examples:

| Target | Op | Header | Value |
|---|---|---|---|
| request | set | `x-debug-mode` | `true` |
| response | set | `Cache-Control` | `no-store` |
| response | remove | `ETag` | - |

### Query Rewrite

Query Rewrite only takes effect before the request goes upstream.

Supports:

- `set`: add or override a query param
- `remove`: delete a query param

Examples:

| Op | Param | Value |
|---|---|---|
| set | `env` | `staging` |
| remove | `utm_source` | - |

### Body Rewrite

Can target request or response, with two modes:

**Replace mode** (whole-body replacement):
- Replace the entire body with custom content
- Also set the `Content-Type`

Example response JSON:

```json
{
  "ok": true,
  "source": "aiproxy"
}
```

**Fields mode** (field-level modification):
- Locate and modify/delete specific fields by JSON Path
- Supports object paths like `data.user.name` and array indices like `items[0].name`
- Supports the `$.` prefix (e.g. `$.data.user.name`)
- Each field supports:
  - `set`: set the field to a typed value (string / number / boolean / null / JSON)
  - `remove`: delete the field
- In fields mode you still need to set `Content-Type` (usually `application/json`)

Fields-mode example — modifying a JSON response:

| Op | Path | Type | Value |
|---|---|---|---|
| set | `user.name` | string | `Jane` |
| set | `user.enabled` | boolean | `true` |
| remove | `debug` | — | — |

Original body:

```json
{"user":{"name":"Alice"},"debug":true}
```

After rewrite:

```json
{"user":{"name":"Jane","enabled":true}}
```

### Redirect Rewrite

Redirect Rewrite only takes effect before the request goes upstream. It changes the target URL.

Options:

- **Preserve Path**: keep the original request path
- **Preserve Query**: keep the original request query

Example:

Original request:

```text
https://api.example.com/v1/users?id=1
```

Target:

```text
https://staging.example.com
```

With both path and query preserved, the final request becomes:

```text
https://staging.example.com/v1/users?id=1
```

## Rule tester

The **Test** panel on the right verifies whether the current rule will hit, before saving.

Inputs:

- Sample URL
- Method
- Stage

Outputs:

- Whether it hits
- The miss reason, e.g. Method mismatch, URL mismatch, Stage mismatch
- A summary of the actions expected to run on a hit

## Create a rule from a session

Right-click a request in the Sessions list and choose **Create Rewrite Rule**.

AIProxy auto-fills:

- The current request URL
- Host + Path as the URL Pattern
- The current HTTP Method
- The default request stage
- A header-rewrite draft you can save immediately

This is the recommended path, especially for generating rules quickly from real traffic.

## View hit records & diff

Open a session and click the **Automation** tab in the Response area.

If that request matched a Rewrite, the page shows:

- The matched rule name and ID
- The Rewrite type
- The execution stage
- The result: success / skipped / failed
- Duration
- The before/after diff

Diff by type:

- Header: original vs. rewritten header values
- Query: original vs. rewritten param values
- Body: original vs. rewritten body preview; in fields mode, each field's before/after values
- Redirect: original vs. rewritten URL

## Execution order

Request stage:

```text
Rewrite -> Map -> Script(onRequest) -> Breakpoint -> Throttle -> Upstream
```

Response stage:

```text
Upstream / Local Response -> Response Rewrite -> Script(onResponse) -> Breakpoint -> Throttle -> Client
```

Notes:

- When `Map Local` returns a local response directly, the request-stage Script doesn't run, but response-stage Rewrite / Script can still process that returned content
- When the response body exceeds the capture limit (currently 20 MiB), AIProxy skips response Body rewrites to avoid performance issues with large files
- HTTP/2 and HTTP/1.1 both support request/response body rewrites, including JSON field rewrites
- For SSE responses, Response Body field rewrites apply per event while the stream is live; whole-body Replace still waits for the complete response

## Managing rules

- **Bulk operations**: tick row checkboxes to reveal a batch bar with **Enable / Disable / Delete / Done**; delete asks for confirmation and reports partial failures via toast.
- **Drag to reorder**: rows have a drag handle; dropping a row elsewhere recomputes priorities so list order equals execution order (top = highest priority).
- **Unsaved-draft guard**: leaving the Rules page, switching tabs, selecting another rule, creating a rule, or applying a template while the editor is dirty asks "Unsaved changes … discard?" before proceeding.
- Field-level validation errors render under each offending field after the first save attempt; alerts are reserved for save errors and cross-field warnings.

### Agent Rewrite rules

The Rewrite list can contain two kinds of rules created through [Agent Access](./agent-access.md): in-memory temporary rules from legacy `create_agent_rule`, and persistent or ephemeral Rewrite rules from automation experiments. Both show an **Agent** chip, but their lifecycle differs:

- **Legacy temporary rules** expire after 600 seconds by default and at most 3600 seconds. They live only in memory, disappear on restart, and are removed by **Clear all Agent rules** or `remove_agent_rules`.
- **Automation ephemeral rules** show an `Agent · Ephemeral` chip and expiry. TTL is 60-3600 seconds. They are read-only and leave when the experiment expires, the app restarts, or you clear the experiment.
- **Automation persistent rules** show an `Agent · Persistent` chip and keep affecting matching traffic. They are read-only in the rule list; open **Rules → Agent Experiments** to roll back the change set, or choose **Convert to my rules** before editing.
- Duplicating an Agent rule creates a normal persistent copy without the Agent source or expiry metadata. Duplication is not rollback: the original Agent resource remains until you explicitly roll it back or clear it.

Use this closed loop to verify an automation Rewrite:

1. `validate_automation_plan` checks match conditions, priority, conflicts, and returns `planHash`.
2. `apply_automation_plan` applies the plan; confirm the change is `active` and a runtime generation was published.
3. `verify_automation_change` records assertions with `offline`, `proxy`, or `external` evidence.
4. `get_automation_change` shows before/after versions, evidence, limitations, and cleanup state. Historical body values require current session and body access. Pass `includeBodyValues:true` to request them explicitly.
5. Call `rollback_automation_change` or `clear_agent_automation` when the task ends.

`offline` proves only offline matching and transformation. `proxy` proves the expected HTTP result for a controlled request through AIProxy. `external` proves that a real client produced a matching session after activation. None proves correct visual rendering on its own. Agent `replay_session` **does not pass through Rewrite rules** and is never evidence that the rule worked. For `external`, have the real client or another test tool resend first, then pass the new session to the verifier.

## Invalid-combination guards

This version refuses to save these easily-misunderstood combinations — Save does nothing until you fix the Stage or Target, and a warning explains why:

- Query Rewrite at the response stage
- Redirect Rewrite at the response stage
- A request-stage rule that picks a response Header / Body target
- A response-stage rule that picks a request Header / Body target

## FAQ

### Q: The rule is saved but doesn't take effect?

Check:

1. Whether the rule is enabled
2. Whether the URL Pattern matches the full URL
3. Whether the HTTP Method matches
4. Whether the Match Stage matches
5. Whether a higher-priority rule modified the URL or related fields first
6. Whether the Automation tab shows skipped / failed records

### Q: Why can't Query / Redirect be used at the response stage?

Query and Redirect modify the request URL about to go upstream. By the time the response comes back, the request target is already fixed, so these actions only make sense at the request stage.

### Q: How do multiple Rewrite rules execute?

Within the same stage, matched Rewrite rules run in priority order, high to low. A later rule may see the request or response as modified by an earlier rule. Within one rule, its actions run strictly top to bottom.

### Q: What's the difference between Rewrite and Script?

Rewrite fits common, structured, low-barrier rewrites like Header, Query, Body, and Redirect. Script fits complex conditions, dynamic logic, field-level processing, and custom mocks. Prefer Rewrite in general; reach for Script for complex cases.

## Localized interface terminology

The Chinese interface uses 改写规则, 消息头, 查询参数, 消息体, and 重定向 for rule labels. Request and response targets use 请求 / 响应; preview summaries use 请求头 / 响应头 and 请求体 / 响应体. Actual rule values, API fields, and Content-Type identifiers remain unchanged.
