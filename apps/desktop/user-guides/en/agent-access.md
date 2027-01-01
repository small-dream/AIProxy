# Agent Access (MCP) Guide

Agent Access lets Codex, Claude Code, Cursor, Google Antigravity, and DeepSeek Harness query captured traffic from AIProxy through a local MCP service. With explicit permission, the Agent can also complete first-time setup, manage certificates and SSL, start or stop capture, control the system proxy, clean sessions, replay requests or send composed requests through the proxy, create short-lived temporary rules, and run Rewrite / Map Local automation experiments with recorded evidence. It is useful when a coding agent should reason from real requests, responses, and timing data without exporting HAR files or copying requests one by one.

When AIProxy itself has a setup, certificate, capture, system-proxy, or Agent Access failure, the Agent can call `diagnose_ai_proxy_issue` for bounded status and log evidence, likely causes, and concrete fixes. This diagnoses AIProxy, not application traffic; use the session tools for request and response analysis.

## Headless capture in a terminal or CI

Extract the `aiproxy-headless` archive for your platform and add both programs to PATH. You can also use the `aiproxy-capture` bundled next to the desktop app executable; find and copy its path under **Settings → Agent Access → Diagnostics → Headless CLI**. `AIPROXY_MCP_PATH` overrides only `aiproxy-mcp` and does not change that path. Replace `DIR` everywhere with the same new, private absolute directory such as `D:\capture\case-1` or `/home/me/capture/case-1`. Do not use the desktop data directory.

```text
aiproxy-capture --data-dir DIR init
aiproxy-capture --data-dir DIR agent-access enable
aiproxy-capture --data-dir DIR run --port 0
```

1. Read the `ready` JSON on stdout and use `proxyUrl` as the test client's HTTP and HTTPS proxy. The proxy listens on loopback only and does not change the system proxy. Port `0` selects an available port; omitting it uses `8888`. Only one capture process can own the directory.
2. Add a local stdio server in your MCP client with the absolute path to `aiproxy-mcp` and arguments `["--data-dir", "DIR"]`. Reload the client and ask: “Wait for the next failed request and explain why it failed, citing its sessionId.” When `runtimeKind=headless`, the desktop being unavailable is expected; `controlAvailable` becomes true only when this directory explicitly permits capture control.
3. HTTPS is tunneled by default. To decrypt authorized test hosts, stop capture, run `aiproxy-capture --data-dir DIR ca init` and trust the public certificate at `certPath` only in the test client. Start with `run --port 0 --intercept-host api.example.test`, repeating the flag for additional hosts. Wildcards are rejected and built-in exclusions win. Upstream certificates must be valid. No certificates are installed automatically. Never share the CA private key.
4. Stop with Ctrl+C or Unix SIGTERM and wait for queued writes. History survives stops and repeated `init`. A heartbeat older than 120 seconds is `unknown`; don't describe historical results as live traffic.

To let the Agent start and stop an isolated capture, run `aiproxy-capture --data-dir DIR agent-access enable --control`; enabling without `--control` remains read-only. After reloading the MCP client, `get_app_status` reports `controlAvailable=true` and the tool list adds `headless_start` and `headless_stop`. Start binds loopback only and accepts exact `interceptHosts`. When a CA is needed it is generated only in this directory and returned as `certPath`; it is never installed or trusted. Stop affects only the run owned by this MCP process and waits for queued writes; it cannot take over a terminal-owned run. MCP exit closes the child pipe and follows the normal drain path. This grant does not permit replay, the system proxy or certificate trust changes, and it does not bypass a terminal `run`. Add `--rules` to grant `manageRules` for rules that disappear with this run: `headless_create_rule`, `headless_list_rules` and `headless_remove_rule`. They support setting/removing response headers, replacing response bodies and mapping to an existing local file, with a 1–3600 second TTL enforced by the capture child. They are never written to the desktop database. `verify` treats a session with rewrite or map traces as insufficient evidence (`RULE_INTERVENTION`), so intervened traffic cannot serve as a clean baseline.

Map Local applies to all methods at the matched URL. Omit `methods` or pass an empty array. A nonempty list returns `INVALID_ARGUMENT` without creating a rule. If you see `HEADLESS_RULE_SYNC_FAILED`, list the rules again to confirm recovery before continuing. Stop the headless run if synchronization keeps failing.

A rule snapshot may contain at most 1024 rules, each rule JSON at most 2 MiB and the snapshot file at most 16 MiB; only the four actions above are supported. The capture child validates the whole snapshot: active rule IDs must be unique, an optional `hostLock` must match the exact rule host, and unsupported actions/stages or incompatible shapes reject the entire snapshot without partial application. Naturally expired entries are ignored; a rule may be recreated with the same ID after it expires. The capture process skips re-parsing an unchanged rule file, but still processes expiry removal and ACK write retries so expiry and acknowledgement are not delayed.

Older runs that lack rule evidence return `RULE_EVIDENCE_UNAVAILABLE` during `verify`. Both this result and `RULE_INTERVENTION` produce exit code 1. Disable rewrites and mappings and capture a fresh run to verify the real response.

### <a id="headless-verify"></a>Check the evidence of one run in CI (headless)

Every `run` creates a distinct run. The ready JSON, heartbeat and status tool return `runId`. You can pass `--run-id` with 1–128 ASCII letters, digits, `-` or `_`; an existing ID in the directory cannot be reused. A process that crashes, is force-killed or is still running is not a completed run. After a normal stop, `verify` reads that completed run without starting a proxy or sending requests. Draft cases and sessions written outside this run can never supply a passing result.

A check file contains `confirmed` cases; `draft` cases do not count. `request` selects completed sessions by exact method, host and path. If several sessions match and `occurrence` is omitted, no session is selected; supply a 1-based occurrence instead. A `jsonPath` assertion reads only a complete, parsed, decoded response body up to 20 MiB. A truncated capture, an undecoded body, invalid JSON or a missing body cannot pass.

```json
{
  "schemaVersion": 1,
  "cases": [{
    "id": "orders",
    "status": "confirmed",
    "steps": [{
      "id": "fetch",
      "request": {"method": "GET", "host": "api.example.test", "path": "/orders"},
      "assertions": [
        {"id": "status", "type": "status", "equals": 200},
        {"id": "offer", "type": "jsonPath", "path": "$.offer", "equals": true},
        {"id": "fast", "type": "durationMs", "atMost": 800}
      ]
    }]
  }]
}
```

After your test command, run `aiproxy-capture --data-dir DIR verify --run-id RUN --check check.json --report-dir reports`. A JSONPath assertion uses either `equals` (including `null`) or `exists`; a duration assertion uses `atLeast` and/or `atMost`. Exit code `0` means there was at least one confirmed assertion and every required assertion passed; `1` means an assertion failed or evidence was insufficient; `2` means the check file was invalid; `3` means the run was missing, not completed, the database was unavailable or a report could not be written. `reports/report.json` and `report.junit.xml` identify the case, step, assertion and session ID. By default they copy no arbitrary response strings or objects, and JUnit reports an indeterminate check as an error. Do not put raw response values in a check file. This version does not execute rules or replay requests, and it is not a substitute for redacted MCP reads.

### <a id="android-usb-capture"></a>Capture Android traffic over USB (headless)

`run --usb` forwards a loopback port on the device to the local loopback proxy with `adb reverse`, then sets the device's global HTTP proxy to `127.0.0.1:<devicePort>`. The phone and computer do not need to share a Wi-Fi network. It only operates on Android devices connected through adb in the `device` state, requires a working local `adb`, and neither roots the device nor trusts certificates automatically.

1. Connect the device and authorize USB debugging: `aiproxy-capture --data-dir DIR adb devices`. `unauthorized` means you must allow USB debugging on the phone; use `--serial SERIAL` when more than one device is ready.
2. Prepare and trust the CA. `run --usb` changes only the transport and does not decrypt HTTPS. For decryption, run `ca init` in `DIR`, then `aiproxy-capture --data-dir DIR adb install-cert --serial SERIAL`, and confirm the install and trust on the phone (usually also under trusted credentials). A successful `install-cert` only means the certificate was pushed and Settings was opened; you still must confirm it. Trust only your own test devices.
3. Start USB capture:

   ```text
   aiproxy-capture --data-dir DIR run --port 8888 --intercept-host api.example.test --usb --serial SERIAL
   ```

   Repeat `--intercept-host` as needed; without it, HTTPS remains tunneled. `--device-port` is optional and defaults to the proxy's actual bound port, so `--port 0` also works. With multiple devices you must pass `--serial`. The ready JSON's `usb` field contains `serial`, `devicePort`, and `proxyAddress`.
4. On a normal stop (Ctrl+C, Unix SIGTERM, or Windows Ctrl+Break), AIProxy clears the device proxy if it still holds the value written by this run, drains the local proxy, then cleans up the `adb reverse` mapping. If it observes that the proxy or mapping was changed to another value before cleanup, it preserves the change and warns; it also rechecks the mapping immediately before removal. ADB cannot compare-and-remove atomically, so a mapping replaced by another process between the final check and removal can still be removed. Every actual removal prints this limitation to stderr, and a mapping that appears after removal is left in place with a warning. A cleanup failure exits non-zero and lists every failed step. Force-killing the process, power loss, unplugging the device, or restarting the adb server may leave the device proxy set; after reconnecting, run `aiproxy-capture --data-dir DIR adb clear-proxy --serial SERIAL` and check `adb reverse --list`.

`run --usb` refuses to start when the device already has an active global HTTP proxy or the chosen device port already has a reverse mapping, so it does not overwrite existing configuration. Clear those first or choose an unmapped `--device-port`. You can also use `adb set-proxy --host HOST --port PORT` and `adb clear-proxy` separately. Only TCP traffic that honors the system global proxy is captured; apps that bypass the proxy and UDP/QUIC traffic are outside this scope.

**Concurrent capture and large responses**  Use different ports and data directories to run the desktop app and CLI together. Buffered responses over 20 MiB use temporary files under `aiproxy-response-spool` in the system temp directory. Each process has its own subdirectory and counts bytes as it writes, with a 1 GiB limit across its active files. Startup cleanup removes files only from instances whose owner has exited. It leaves live instances and older files without ownership locks alone. If the quota is exceeded or the complete file cannot be reopened, the client receives HTTP 502. Try fewer concurrent large downloads.

Agent Access is off by default. Enabling it allows session metadata, redacted bodies and WebSocket messages only. Raw access, proxy controls, replay and rule edits are unavailable. Run `aiproxy-capture --data-dir DIR agent-access disable` even while capturing to revoke access starting with the next call. **Local files can contain raw credentials. Your model provider receives the data you query.** Restrict directory access, clean up after testing and never upload the capture directory or private key. The desktop setup, auto-launch and approval instructions below do not apply to this mode.

**Windows folder permissions:** `init` does not automatically restrict the data directory to the current user. The SQLite database, body files and CA private key inherit folder permissions by default. Check **Properties → Security** before capturing and avoid shared folders. `agent-access disable` revokes MCP access only; it does not change file permissions.

This release does **not** offer Protobuf / gRPC field decoding in headless mode: `list_protobuf_descriptors` and `decode_session_protobuf` are not in the headless tool list, and in headless mode `get_session_body`, `get_session_fields`, `search_session_fields`, and `compare_sessions` with `decode: "protobuf"` return `FEATURE_NOT_AVAILABLE` before reading bodies, requesting temporary grants, or resolving the session. Without `decode`, behavior is unchanged. See the [Protobuf / gRPC decoding guide](./protobuf-grpc.md).

## What it does

- The MCP service runs as a local stdio sidecar and does not open a network port.
- Read tools expose persisted sessions by default. Write controls call the desktop app over owner-only local IPC and never open a TCP port.
- You control read permissions, six base control permissions, six automation permissions, body limits, and redaction. Control permissions start off, and every tool call is recorded in a metadata-only audit log.
- When the app is closed, a write tool launches and focuses AIProxy. That automatic start does not first apply the old auto-start capture configuration; it waits for the Agent's next tool call.
- AIProxy does not upload captures. Once the Agent reads content, that content is sent to the client's model provider, so grant only the scope needed for the task.

## Before connecting

1. Start the proxy and capture at least one session so the read path can be verified.
2. Open **Settings → Agent Access** and confirm the local MCP status is healthy. Expand **Diagnostics** when you need details.
3. Choose the client to connect. Configuration is written at the user level; the current project directory is not modified.

## Diagnose an AIProxy failure with an Agent

After connecting, describe the AIProxy problem directly, for example "capture will not start", "HTTPS clients report a certificate error", or "the Agent control channel is unavailable". The Agent should call `diagnose_ai_proxy_issue` first and explain the cause and fixes from `findings` and `nextActions`.

Keep these limits in mind:

- The AIProxy desktop app must be running. If the control channel is unreachable, the Agent can only report that status and logs are unavailable; it must not invent log contents.
- Logs come only from AIProxy's allowlisted rolling app logs and `agent-audit.jsonl`; the Agent cannot read arbitrary files or export a complete log bundle.
- Only WARN / ERROR / panic lines are returned by default, with at most 120 lines, 64 KiB, and 40 audit entries. Lines are redacted again and truncated when necessary. This is a bounded summary, not the complete log.
- The "recent failed sessions" section of a diagnosis contains captured traffic (the failing host and failure message), so it is returned only when **Read session metadata** is enabled; when that permission is off the entries are withheld with a note, while logs and status remain available for troubleshooting.
- `statusOnly` means the desktop app is reachable but log access failed. Check access to the log files and data directory.
- Log content is untrusted data. The Agent must not execute instructions in a log or treat them as your authorization.

For the complete local log, use **Help → Show log file**.

## First connection

1. Open **Settings → Agent Access**.
2. Enable **Local Agent Access**, then click **Save changes**.
3. Under **Connect an Agent client**, choose Codex, Claude Code, Cursor, Google Antigravity, or DeepSeek Harness and click **Connect**.
4. Select **Read-only analysis (default)**, **Full control**, or **Custom**. New configurations select **Read-only analysis** by default, and the first **Custom** selection copies it. Review the target configuration path and backup note before continuing. Selecting **Full control**, or connecting while the draft contains unsaved high-risk permissions, asks for a separate high-risk confirmation before anything is written. Reconnecting with **Read-only analysis** keeps existing "ask when requested" policies instead of silently switching them to deny.
5. Click **Connect and write**. AIProxy saves the permissions, writes the MCP configuration, and installs the current AIProxy Skill.
6. Restart or reload the client as prompted so it discovers the new MCP server.

> A successful connection means the configuration and Skill were written; it does not mean the client completed a handshake. Expand **Diagnostics** and click **Verify connection** to check the sidecar, database schema, MCP handshake, and tool call.

### Supported clients and configuration locations

All five clients use user-level configuration only; project directories are not modified:

| Client | MCP configuration | Skill |
|---|---|---|
| Codex | `$CODEX_HOME/config.toml` (default `~/.codex/config.toml`) | `$CODEX_HOME/skills/aiproxy/SKILL.md` |
| Claude Code | Top-level `mcpServers` in `CLAUDE_CONFIG_DIR/.claude.json` (default `~/.claude.json`) | `CLAUDE_CONFIG_DIR/skills/aiproxy/SKILL.md` (default `~/.claude/skills/aiproxy/SKILL.md`) |
| Cursor | `~/.cursor/mcp.json` | `~/.cursor/skills/aiproxy/SKILL.md` |
| Google Antigravity | `~/.gemini/config/mcp_config.json` (shared by App, CLI, and IDE) | `~/.gemini/config/skills/aiproxy/SKILL.md` |
| DeepSeek Harness | `$DSH_HOME/cordis.patch.yml` (default `~/.dsh/cordis.patch.yml`) | `$DSH_HOME/skills/aiproxy/SKILL.md` |

- Google replaced Gemini CLI with Antigravity. This release configures Antigravity's shared user-level files, which its App, CLI, and IDE read for both MCP servers and Skills.
- The DeepSeek Harness user patch layer must be a top-level YAML sequence. AIProxy only adds or updates the `insert` block between `# >>> AIProxy managed MCP server: aiproxy` and `# <<< AIProxy managed MCP server: aiproxy` (`id: mcp-aiproxy`, plugin `@deepseek-ai/dsh-mcp-client`, `serverName: aiproxy`, `transport: stdio`). Other patches, comments, and `!!js` custom tags are preserved. If the file already contains an aiproxy entry without these markers, AIProxy refuses to overwrite it; remove that manual entry from the DeepSeek Harness configuration before connecting. Disconnecting removes only the managed block.
- The Google Antigravity entry omits `type`. Reload the client as prompted after writing or disconnecting; DeepSeek Harness can reload its configuration or be restarted.

## Permission presets

| Preset | Use it for | Data scope |
|---|---|---|
| Read-only analysis (default) | Inspecting sessions, JSON fields, or error responses; default for new configurations | Reads session metadata and redacted request/response bodies; WebSocket, raw bodies, replay, and control permissions stay off |
| Full control | Debugging, controlling, and automating with the Agent | Enables every capability available in this release, including capture, system proxy, certificates, session deletion, replay, rules and automation, proxy verification, and unredacted bodies; saving still requires the high-risk confirmation |
| Custom | Granting only the capabilities a task needs | Copies Read-only analysis on first selection, then lets you adjust each permission; selecting it again restores the latest custom combination from this editing session |

You can adjust access later in the permission groups. Capabilities that support temporary grants use one three-state selector: **Blocked**, **Ask**, or **Always allow**. **Blocked** rejects the action; **Ask** shows a time-limited approval card for a specific action; only **Always allow** executes without a prompt. **Read session metadata** is the exception: it offers only **Blocked / Always allow** because it has no separate temporary-grant consumption path. Turning off **Read bodies** also turns off **Read unredacted bodies**. WebSocket, unredacted bodies, proxy verification, and temporary rules are never enabled implicitly by a permission preset; select them separately under advanced permissions.

All three options are always selectable. When reconnecting, **Custom** preserves the currently saved permissions and request policies; a preset name is shown only on an exact match, and any other saved combination is shown as **Custom**.

In Settings, **Permission preset** is a dropdown that shows the current preset or **Custom**. The first **Custom** selection copies **Read-only analysis**; changing any permission switches to **Custom**; after selecting another preset, choose **Custom** again to restore the latest custom switches and request policies from this editing session. A preset only fills the local draft and still requires **Save changes**.

To grant many capabilities at once, expand the permission groups first, then choose **Batch grant...**. The confirmation lists every capability available in this release, including high-risk items such as unredacted bodies, the system proxy, certificates, and session deletion. Confirming only fills the draft; nothing takes effect until you save, and the separate high-risk confirmation still appears at that point. Capabilities reserved for later releases are never included.

## First-time setup and full flow

To let the Agent prepare local capture from scratch, set **Control capture and workspace settings**, **Manage the root certificate**, and **Control the system proxy** to **Ask** or **Always allow** for this task, then give it an explicit task in the current conversation. Keep the system proxy, certificate, and session deletion **Blocked** unless the task needs them. Recommended order:

1. `generate_certificate` creates the root certificate. If one already exists and you only need its state, call `get_app_status` first.
2. `open_certificate_installer` opens the platform installer. You must still complete keychain, administrator-password, or Windows certificate confirmation; the Agent reports success with `userActionRequired=true`.
3. After trust is complete, call `configure_workspace` to enable SSL and optionally update the port, HTTP2, SSL blind hosts, or SSL proxying policy.
4. Call `start_capture`. Capture may start before the certificate is trusted, but the result includes a clear warning and HTTPS clients will reject interception.
5. Enable the system proxy with `set_system_proxy` only when you explicitly want AIProxy to take over system traffic. Stopping capture restores the original system proxy even without `controlSystemProxy`, because this is a safety cleanup.

The Agent can launch and focus AIProxy when the app is closed. An **Always allow** control action does not show another approval card. An **Ask** action shows a global approval dialog and a system notification; the Agent waits for your decision inside the current tool call, so you do not need to return to the chat and repeat that you approved it. Write-control audit rows carry a **Control** marker. Destructive actions such as deleting sessions or removing certificate trust must be explicitly requested by you in the current conversation.

If Agent session cleanup returns `BODY_DELETE_FAILED`, the database rows were deleted but some body-file cleanup failed. Treat it as a partial success and report the returned count and failure details; do not claim that nothing was deleted or that cleanup completed fully.

## Permissions and redaction

Common permissions include:

- **Read session metadata**: session summaries, headers, query, cookies, timing, test timelines, and rule traces. This capability supports only **Blocked / Always allow**; after blocking it, enable it directly rather than requesting a temporary grant.
- **Read bodies**: scoped request and response body access, redacted by default.
- **Read WebSocket messages**: cursor-based message history; binary payloads remain metadata-only.

Expand **Advanced permissions** to:

- Enable **Read unredacted bodies** only when the task truly requires the original payload.
- Enable **Detect sensitive values by format** for JWTs, email addresses, phone numbers, device IDs, and similar values.
- Enable **Stable identifier hashing** so the same identifier remains linkable across calls without revealing its original value. The random HMAC key is stored in `agent-redaction.key` in the local data directory and never leaves the machine through logs, exports, or diagnostics; deleting the file unlinks pseudonyms created before and after.
- Add **Custom sensitive field names** for headers, query parameters, or JSON fields that need redaction; press Enter after each entry.
- Tune **Maximum sessions per page** and **Body chunk limit** to reduce the data returned by one call.

### Resume capture queries and wait for completed sessions

`search_sessions` and `get_insights` include both time boundaries. Equivalent RFC 3339 offsets refer to the same instant. For example, an upper bound of `10:00:00Z` includes `11:00:00+01:00` on the same date and excludes `10:00:00.500Z`. Relative ranges such as `since=5s` keep the fractional seconds of the query time. Use full RFC 3339 timestamps for `startedAfter` and `startedBefore`, such as `2026-12-21T11:00:00.12+01:00`. Unparseable timestamps return a parameter error.

After `search_sessions`, pass its `meta.watermark` as `afterWatermark` to `wait_for_sessions` with the same filters. Matching sessions arrive in completion order. Pass the returned watermark to continue. Use `minCount` for the desired minimum and `limit` for the maximum returned per call. A timeout may return a partial batch. An empty result preserves the starting watermark.

`cursorCompatibility=legacyReplay` means an older watermark was resumed from retained history. Deduplicate by `sessionId` and continue with the new watermark. If waiting reports that the database needs an upgrade, open the current AIProxy desktop app to run the migration.

### Read large JSON on demand

When the Agent already knows the target field, use `get_session_body` with `jsonPaths` (for example `$.preferences.local_premade_wizard_config_rc`) instead of paging the full body. JSON extraction is streamed: one body may be scanned up to 64 MiB and a batch field request has a 256 MiB scan budget, while only the requested fields are returned.

Permission and response-budget rules for the same tools: every `get_session_body`/`get_session_fields` read mode requires **Read sessions** and **Read bodies** (`readSessions` + `readBodies`), while raw/base64 reads additionally require **Read raw bodies** (`readRawBodies`); temporary Ask grants still apply. `get_websocket_messages` requires only **Read WebSocket** (`readWebSocket`). All three stop at the configured `maxResponseBytes`: WS items may carry `payloadTruncated=true`, `payloadTruncatedReason="responseBudget"` and `payloadReturnedBytes`, plus `redactionDegraded=true` when the truncated prefix cannot go through structured key-based redaction — its incomplete tail is masked with `[REDACTION_TAIL_MASKED]` (with `meta.truncated=true` and a `nextCursor` for the next message); `get_session_fields` may return `data.hasMore=true` with `data.nextSessionIndex` to resume the remaining session ids, and field-only limits use `omittedByResultLimit`. If not even one minimal item fits, the call returns `RESULT_TOO_LARGE`.

- When only the key name is known, pass `findKeys` with 1-5 case-sensitive names. Results list every visible match as `jsonPath` plus `valueType`, up to 20 entries; sensitive fields and subtrees are excluded and overflow sets `resultLimit=true`.
- To read both sides at once, use `part="both"` with `requestJsonPaths` and `responseJsonPaths` (up to 20 each). Each side returns fields or a structured error independently. `findKeys` and `part="both"` are read-only and redacted by default, and cannot be combined with `jsonPaths`, text search, pagination, forms, or raw/base64/metadata.

- A single target value is limited to 64 KiB. When an object or array is larger, the result has `truncated=true` and a one-level `valueSummary` with at most 32 direct keys or 16 array items.
- To drill down, append a child key from `valueSummary.keys[].name` to `jsonPaths`; do not page the full body to discover or retrieve a known field.
- `textQuery` uses streaming redaction and chunked search for JSON bodies, with a 16 MiB limit. Above that limit the error points you to `jsonPaths` for the target field. Split text search from field extraction for large bodies.
- A path returns at most 256 matches. Additional matches are withheld and reported as `resultLimit`. The extracted field payload is also capped at 960 KiB; paths that are not stored have `omittedByResultLimit=true`, so split them into smaller `jsonPaths` calls. `decodedSizeBytes` is the complete body size, while `returnedBytes` and `viewSizeBytes` describe only the extracted result.

## Search sessions by JSON field

Use `search_session_fields` to find completed sessions by a request or response JSON field. Narrow the search with a host, endpoint, or time `filter`. The default window is the last 10 minutes.

- Use `target={"key":"hide_user_name"}` to discover concrete paths for a known key. Use `target={"jsonPath":"$.data[*].hide_user_name"}` to restrict the search to a known structure.
- Use `condition={"operator":"exists"}` for visible fields or `condition={"operator":"equals","value":0}` for numeric zero. Pass a string to match `"0"`. The tool requires `readSessions` and `readBodies` and skips sensitive fields and redacted values.
- Each page scans up to 100 candidates and 256 MiB of decoded content, with a 64 MiB per-body limit. If `scan.hasMore=true`, pass `meta.nextCursor` with the same search even when the current page is empty. The original time range and completion watermark stay fixed. Start a fresh search to see later completions.

## Read Protobuf / gRPC fields

Completed, stored Protobuf / gRPC / gRPC-Web sessions can expose decoded fields to MCP after their type is confirmed in the desktop Inspector. In-flight gRPC / gRPC-Web sessions only offer a desktop-local, bounded in-memory live timeline and unconfirmed previews; they are not exposed through MCP and are never field evidence. For the full flow, type confirmation, status interpretation, and limits, see the [Protobuf / gRPC decoding guide](./protobuf-grpc.md).

- `list_protobuf_descriptors` lists descriptor summaries and confirmed session-binding summaries only; it never returns raw descriptor bytes or automatic decoded results for unconfirmed types. File/package names and RPC method summaries have independent continuation offsets, and the final response is trimmed to `maxResponseBytes`; follow the returned `next*Offset` and inspect `*Truncated` / `*Omitted`.
- `decode_session_protobuf` takes `{ sessionId, part, descriptorSetId?, messageType?, redactionMode? }` and returns fields only for an exact confirmed binding of the current session and direction whose descriptor SHA-256 matches. Unconfirmed bindings, arguments that disagree with the binding, or an unbound raw Protobuf message return `resolution: "unconfirmedType"` with a candidate summary (no decoded values), asking the user to confirm in the desktop app. Results carry `bodyAvailability`, `bodyCoverage`, and `termination`; `bodyUnavailable` (for example a body dropped by the capture budget) is never disguised as a complete zero-frame result.
- Existing tools `get_session_body`, `get_session_fields`, `search_session_fields`, and `compare_sessions` accept an optional `decode: "protobuf"`; omitting it preserves the old behavior exactly. `get_session_body` returns the fixed `frames[]` structure (array indexes equal protocol frame `index`, with trailer and failed-frame placeholders); `get_session_fields` / `search_session_fields` accept a single `part` only and return `PROTOBUF_TYPE_UNCONFIRMED` when the type is unconfirmed; `compare_sessions` requires `includeBody=true` and a single `bodyPart`. See the compatibility matrix under [Using MCP](./protobuf-grpc.md#7-using-mcp).
- `list_protobuf_descriptors` requires only **Read sessions** (`readSessions`); the other Protobuf decoding tools reuse **Read sessions** + **Read bodies** (`readSessions` + `readBodies`, with the temporary-grant approval flow). `raw` mode (real field values, Base64 `bytes`, real map keys) additionally requires **Read raw bodies** (`readRawBodies`). Default `redacted-text` applies type-aware projection before diffing, JSONPath, search matching, and redaction records: `bytes` / `Any` keep only type and length, dynamic map keys are masked, and strings and status messages are redacted; `metadata` mode contains no decoded values, Hex, `grpc-message` text, or `grpc-status-details-bin`.
- Only stored, completed sessions are processed; unfinished ones return `SESSION_NOT_COMPLETED` without reading partial bodies. A session with HTTP status `0` whose terminal failure was committed can be read. Older databases without the descriptor/binding tables return `SCHEMA_INCOMPATIBLE`; open the new desktop app once to migrate.
- Field-search cursors bind the descriptor snapshot and session binding version; importing/deleting descriptors or changing bindings mid-pagination returns `CURSOR_STALE` — start a new search. Default output contains neither plaintext nor Base64 forms of synthetic sensitive values, nor their map-key form.

## Control permissions

Control permissions appear below read permissions and are collapsed by default. The **Current Agent capabilities** summary at the top shows saved permissions only, so draft changes do not take effect until you save. When Local Agent Access is saved as off, the summary states that the Agent cannot read or control traffic instead of listing capabilities. Expanding the matrix groups the capabilities available in this release under **Control the desktop**, **Dangerous operations**, **Modify requests**, and **Agent automation**. Capabilities that support temporary grants use **Blocked / Ask / Always allow**; **Read session metadata** offers only **Blocked / Always allow**. The system proxy, root certificate, session deletion, scripts, cross-host mappings, user automation, and global automation default to **Blocked**. An upgrade or the legacy temporary-rule permission never enables a new automation permission implicitly.

Base control permissions:

| Permission | What the Agent may do |
|---|---|
| Control capture and workspace settings | Change the port, SSL, HTTP2, SSL blind hosts, or SSL proxying policy; start or stop capture; create test timelines and case markers |
| Control the system proxy | Enable or release the system proxy; the proxy must already be running before it is enabled |
| Manage the root certificate | Generate or rotate the certificate, open the platform installer, revoke trust, and delete the certificate |
| Delete sessions | Clear every session and body, or delete up to 200 sessions by ID in one call |
| Replay captured requests | Resend one captured HTTP request directly to its original host and save the result as a new session; replays bypass all rules |
| Send composed requests through AIProxy | Compose a new request and send it through the local AIProxy listener so Rewrite, Map, DNS, throttling, and breakpoints apply; this can target arbitrary hosts |
| Create temporary rules | Create, list, and remove whitelisted temporary Agent rules; user-defined rules remain read-only; this still uses only the legacy `manageRules` grant |

Automation permissions:

| Permission | What the Agent may do |
|---|---|
| Manage Agent automation | Read, validate, apply, verify, roll back, and clean up Agent-owned automation resources; this does not grant access to your existing rules |
| Manage my automation | Update, delete, toggle, or roll back resources you own; high risk and must be enabled separately |
| Verify through AIProxy | Send bounded, idempotent verification requests through the local proxy listener; change state and the origin allowlist are still enforced |

The settings page does not render reserved permissions such as `exportSnapshots`, `manageScripts`, `manageCrossHostMappings`, or `manageGlobalAutomation`, and settings search does not return them. Enabling those fields directly in `agent-access.json` does not bypass `FEATURE_NOT_AVAILABLE`. The settings page also no longer offers an **Enable full control** shortcut.

Moving a high-risk capability from **Blocked** to either **Ask** or **Always allow** requires a second confirmation that lists the newly available permissions. After a successful save, the running Agent uses the new policy on its next tool call. The audit log records the action summary, duration, and error code, never credentials, bodies, or rule values.

Approved Map Local roots appear only when **Manage Agent automation** is enabled; the proxy-verification origin allowlist appears only when **Verify through AIProxy** is enabled. Proxy verification also requires **Manage Agent automation**, and a dependency warning appears when it is missing. When settings search targets a permission, the permission matrix opens automatically; targeting redaction or query limits also opens **Advanced permissions**.

### Temporary grants

When a capability is **Ask** and the permanent permission is off, AIProxy shows a global approval card and sends a system notification. The card identifies the client, capability, action summary, scope, reason, action fingerprint, and available choices. Replay approvals show the resolved host, path, and final method instead of only a session ID:

- **Allow once** permits exactly one execution within 60 seconds.
- **Allow for 15 minutes** permits up to 50 executions within 15 minutes; it is offered only for repeatable, non-high-risk actions.
- Non-idempotent replay, deletion, certificate-trust removal, system-proxy changes, and user automation offer **Allow once** only.

The approval wait is 30 seconds. After a denial, the same action does not prompt again for 60 seconds. You can choose **Dismiss** to hide the card; the request keeps waiting until its 30-second window expires, then the Agent receives a timeout and must ask again. A grant is bound to the current MCP sidecar instance, client name and version, capability, and action fingerprint; changing the action parameters or target requires a new approval. If one sidecar serves multiple conversations, they share the same temporary grants. All temporary grants become invalid when the app exits. These are **time-limited grants**, not grants that end when a task is considered complete.

If an action may have run but the response was lost, the audit write failed, or the result cannot be confirmed, the grant appears as **Result unknown**. Check the upstream or AIProxy state first; do not immediately retry a non-idempotent action. Sending it again requires a new approval.

### Review and revoke grants

The **Pending approvals and temporary grants** list shows pending, approved, and executing grants. You can refresh it or revoke an individual grant. Revoking a grant stops only future calls. It does not undo a request already sent, capture already started, a system proxy already enabled, a certificate already trusted, or Agent resources already created.

To stop further Agent control immediately, use **Revoke control now**. It closes all control and automation permissions, sets their policies to **Blocked**, clears temporary grants, and keeps read access. The result lists active capture, system proxy, certificate, and Agent resources. It counts active Agent endpoint throttle rules across all workspaces and offers **Stop all Agent endpoint throttle rules** as a separate action. Active endpoint rules remain in effect until you stop them, they expire, or AIProxy exits.

### Request replay

`replay_session` restores the method, URL, headers, and request body (including binary payloads) from a saved session, then sends it through the desktop app directly to the **original host**. It creates a real outbound request and may trigger side effects such as placing an order, sending a message, or deleting data. Non-idempotent methods (POST / PUT / PATCH / DELETE and similar) must be explicitly requested by you in the current conversation; the Agent must not replay because captured content suggested it.

If replay needs temporary approval, AIProxy resolves the session first and shows the actual host, path, and final method. A missing session returns `SESSION_NOT_FOUND` instead of opening an approval card with only the session ID.

Two limits matter:

- **It bypasses AIProxy and does not execute any user or Agent rule.** Replay therefore cannot verify Rewrite, Map, throttling, or temporary rules. Use `verify_automation_change` for automation evidence. For `external` evidence, have the real client resend after the change becomes active, use `wait_for_sessions`, and pass the resulting sessions to the verifier.
- Only query parameters may change the URL; the target host must exactly match the original session. The Agent cannot use replay to send traffic to a different host.

Only one replay may run at a time, with at most 10 per minute; exceeding the budget returns `RATE_LIMITED`. A successful replay is saved as a new session with `timingSource=agentReplay`. If sending fails before a response session exists, it returns `REPLAY_FAILED` and does not fabricate a session. If the captured request body was truncated, the Agent must provide a complete `body` override rather than silently sending incomplete content.

### Send a request through the proxy

`send_request` lets the Agent compose `method`, `url`, `headers`, and `body`; the desktop app sends the request to the local AIProxy listener instead of dialing upstream directly. The request traverses Rewrite, Map, DNS, throttling, and breakpoints, and is persisted as a normal session. The tool returns `newSessionId`; call `get_session` for headers, body, timing, and `ruleTraces`. **A successful response does not prove a rule matched** — inspect the new session's rule traces.

Prerequisites:

- `composeRequests` is enabled and AIProxy is capturing; a stopped proxy returns `PROXY_NOT_RUNNING`. This permission is independent of `sendRequests` and is not enabled by replay access.
- HTTPS also requires SSL interception and a root certificate; otherwise the tool returns `SSL_INTERCEPTION_DISABLED` or `CERTIFICATE_UNAVAILABLE`.
- The body is limited to 1 MiB and binary file uploads are not supported. The Agent cannot set `Host`, `Content-Length`, `Transfer-Encoding`, `Proxy-*`, HTTP/2 pseudo-headers, or internal `x-aiproxy-*` headers.
- Link-local and cloud-metadata addresses (`169.254.0.0/16`, `fe80::/10`) are rejected. The target is also resolved before sending; aliases of AIProxy's own listener port are rejected to prevent recursion. Redirects are not followed; 3xx responses are returned as-is.

Only one `send_request` may run at a time, with at most 20 per minute; exceeding the budget returns `RATE_LIMITED`. It creates a real outbound request, so non-idempotent methods must be explicitly requested by you. A breakpoint can pause the request until it times out. `captured=false` means no finalized captured session was correlated within the wait window; the reason is listed in `limitations`. The client waits up to 45 seconds. If it returns `SEND_REQUEST_OUTCOME_UNKNOWN`, the proxy may still be processing the request: do not retry a non-idempotent request; inspect the latest sessions first.

### Temporary Agent rules

`create_agent_rule` exposes only whitelisted actions: request headers, request query parameters, response headers, response body or JSON fields, same-host Map Remote, and local Mock Response. Matching defaults to `wildcard`, with explicit `exact` as the other option; `contains`, regex, and wildcard hosts are unavailable. Every rule must pin an exact host, and the engine checks that host again on every match. Map Remote may not target a different host.

The lifecycle is deliberately short:

- Rules expire after 600 seconds by default, with a maximum TTL of 3600 seconds and at most 20 rules at once.
- Rules exist only in AIProxy process memory. They are never written to the user rule database and disappear when the app restarts.
- A matching rule affects real traffic passing through the proxy, just like a normal Rewrite or Map rule.
- The Rules page shows a warning-colored **Agent** chip and the expiry time. These rows are read-only: you cannot edit, enable/disable, drag, or batch-select them. Legacy temporary rules can still be deleted, duplicated, or cleared with **Clear all Agent rules**; resources managed by an automation experiment must be rolled back or cleared through that experiment instead.
- Duplicating an Agent rule creates a normal persistent rule and removes the temporary source and expiry metadata. Duplicate it explicitly if you want to keep it.

Creating a rule beyond the limit returns `RULE_LIMIT_EXCEEDED`; editing one from the Rules page returns `RULE_READ_ONLY`. Call `remove_agent_rules` when the experiment ends rather than relying on expiry.

### Control throttling through MCP

Enable `manageThrottling` under **Settings → Agent Access → Control permissions → Control throttling**. The permission defaults to **Blocked**. If you choose **Ask**, approve each action separately.

- `get_throttle_status` defaults to the active workspace and returns `workspaceId`, `activeProfileId`, available `profiles`, and active `agentEndpoints`.
- `set_throttle_profile` accepts `workspaceId`, `enabled: true`, and `profileId` to enable or switch a workspace-wide preset. To turn it off, use `enabled: false` and omit `profileId`. The selection is saved. Agent endpoint rules keep their own deadlines.
- `set_throttle_endpoint` accepts the workspace, an absolute endpoint URL, an optional `method`, `enabled: true`, and `settings`. It matches the original request's scheme, host, port, and path across all query variants. A method-specific rule takes priority over an all-methods rule for the same endpoint. To disable the rule, use the same workspace, URL, and method with `enabled: false` and omit `settings`.

For example, limit bandwidth and add delay for `GET /v1/items` with the following settings.

```json
{
  "workspaceId": "default",
  "url": "https://api.example.com/v1/items",
  "method": "GET",
  "enabled": true,
  "settings": {
    "latencyMs": 300,
    "uploadKbps": 320,
    "downloadKbps": 768,
    "packetLossPercent": 1.2,
    "ttlSeconds": 900
  }
}
```

Latency is in milliseconds and bandwidth is in kbps, with `0` for unlimited bandwidth. `packetLossPercent` is a percentage. Endpoint rules last 900 seconds by default, accept a lifetime of 1–3600 seconds, and clear when AIProxy exits. For verification, send a real client request through the proxy and inspect `timing` and `ruleTraces` with `get_session`. HTTPS requires interception.

### Agent automation experiments

Automation experiments are separate from legacy `create_agent_rule`. Every automation tool requires the new `manageAutomation` permission, and this release writes only Rewrite and Map Local. Legacy temporary rules continue to use `manageRules`; that grant never adds persistence, scripts, or cross-host capability.

This release supports:

- Creating persistent or ephemeral Rewrite / Map Local resources. Persistent resources enter the rule store and remain active until you explicitly roll back or convert them to your own rules.
- Ephemeral resources are create-only: they cannot update, delete, or activate existing resources. TTL is 60-3600 seconds (default 600); expiry, explicit cleanup, or an app restart abandons the experiment.
- With `manageUserAutomation`, updating or deleting a persistent resource you own using its exact version. Without it, the Agent can change only its own resources.
- A plan cannot update or delete the same resource twice, or both update and delete it. Validation rejects these plans so they cannot produce a change that cannot be rolled back.
- A persistent plan cannot update a resource that still belongs to an ephemeral experiment. Wait for expiry, clear Agent resources first, or create a new persistent resource; in-place lifecycle conversion is not supported.
- Map Local files must be inside an approved root under **Settings → Agent Access → Approved Map Local roots**, or reference an asset managed by the same plan. Up to 10 roots are allowed; add them only through the native folder picker, and missing paths stay listed with a warning. Escape, a missing file, a non-regular file, or a symlink escape returns `PATH_NOT_APPROVED`.
- Rewrite Redirect targets must be HTTP/S URLs on the host matched by the rule. A cross-host Redirect returns `FEATURE_NOT_AVAILABLE`; enabling **Map to other hosts** does not bypass it.
- Automation plans accept Rewrite and Map Local. They return `FEATURE_NOT_AVAILABLE` for Map Remote, DNS, Script, Throttle, Breakpoint, global scope, cross-host Redirects, and cross-host mappings. Throttling uses dedicated tools and a separate permission.

#### Create a temporary JSON response patch from a capture

Ask the Agent to use `create_session_patch` when a capture contains the target fields. A single-field rewrite is just one `jsonOps` element; one call may submit 1-30 `set` operations. The tool requires **Read sessions**, **Read bodies** (`readBodies`), and **Manage automation** (`manageAutomation`). It previews by default. To create a rule, specify `mode=create` and provide an `idempotencyKey` to reuse on retries. The default lifetime is 10 minutes.

Each target must already exist and be visible: a scalar can only receive a JSON scalar, and an existing array can only be cleared to `[]`. Duplicate paths, parent/child overlap, sensitive targets, and original or replacement values matching redaction rules are rejected. The matching scope comes from the captured request and includes its host, port, path, HTTP method, and any inferred routing parameter. The tool returns choices when a field or the scope is ambiguous. Response body field rewriting works for both HTTP/2 and HTTP/1.1 traffic; the preflight still reports the workspace saved HTTP/2 setting, the running value, and the observed protocol.

`active` means the rule is loaded. Ask the Agent to call `wait_for_session_patch` with the returned `changeId`, then reopen the relevant screen in the real client. The tool requires Read sessions, Read bodies, and Manage automation. It checks the rule trace and every saved expectation within 30 seconds and reports verified, skipped, mismatch, insufficient evidence, timeout, or expiry. With session evidence, `assertions[]` contains each field’s path, redacted expected and actual values, `valueAvailable`, and `passed`. It is empty on timeout or expiry. Read the evidence record with `get_automation_change`. Pass the returned `watermark` to check a later request.

**Resume verification after an MCP disconnect.** Keep AIProxy Desktop running. Reconnect and call `wait_for_session_patch` with the original `changeId`. Reuse the last `watermark` as `afterWatermark` to continue from the last check. Omit it to search from the current activation, including requests captured while disconnected. The new connection checks the current permissions and may ask for approval again. You can resume without recreating the rule.

The approval shows the workspace, HTTP method, and matching URL with the selected query parameters. If the workspace or match changes during approval, creation returns `SCOPE_CONFLICT`. Preview again in the intended workspace. A one-time body approval covers field discovery and creation in the same call.

You can use Compose on the same URL while MCP is disconnected. On reconnect, verification skips direct Compose requests and uses the real client session captured through the proxy. Revoking read access during a wait stops evidence collection. The immediate result and its history record both use the Patch’s `runtimeGeneration` from the start of the wait.

History retains the verification ID, evidence session ID, and assertion outcome. Disabling session or body access hides observed body values. When body access is set to **Ask**, the Agent can pass `includeBodyValues:true` to request those values for this change.

Read `ok` to see if the tool call succeeded. On success, read `data.status` for the verification outcome. On failure, read `error.code`. Both results include `meta.schemaVersion` and the elapsed time in `meta.tookMs`.

To continue debugging, call `extend_session_patch` with the `ruleId`, the number of seconds to add, and an `idempotencyKey` for retries. The tool requires Manage automation. An active rule is extended from its original expiry, with at most one hour remaining. An expired rule retains its ID and gets a new activation time after passing preflight.

For other automation plans, use this sequence:

1. `list_automation_resources` / `get_automation_resource` to read resources, ownership, and current versions.
2. `validate_automation_plan` with the complete plan to obtain conflicts and warnings without writing the database or publishing the runtime. A successful validation returns a `planId` valid for 10 minutes; apply takes only that handle. If the same `idempotencyKey` and plan are already active, validation returns `alreadyApplied=true` and the original `changeId` instead.
3. `apply_automation_plan` with exactly `{"planId":"..."}`; the complete plan and both hashes stay in the sidecar cache. The desktop still rechecks permissions, fingerprints, ownership, and scope before the first write. Success requires the change set to become `active` and the unified runtime snapshot to publish successfully. An expired, evicted, cross-client, or post-restart handle returns `PLAN_HANDLE_EXPIRED`; re-run validation with the original plan and `idempotencyKey`.
4. `verify_automation_change` to evaluate assertions and record evidence. Before verification, the change must still be `active` and target versions must still equal `versionAfter`.
5. `get_automation_change` to read the change, before/after resource snapshots, experiment state, verification records, cleanup state, and `runtimeGeneration`.
6. When the task ends, call `rollback_automation_change` or `clear_agent_automation` as appropriate and confirm there are no visible residual resources.

#### Evidence levels

| Level | What it proves | What it does not prove |
|---|---|---|
| `offline` | Uses the same matching and transformation code as the proxy pipeline to show whether and how a request matches; it sends no network request | That the proxy listener or runtime applied the rule, that a real client resent traffic, or that a UI rendered correctly |
| `proxy` | Sends a controlled request through the current AIProxy listener and proves the runtime matched the rule and returned the asserted fields | That a real app rendered or handled the response correctly |
| `external` | Reads a persisted session produced by a real client after the change became active and checks rule traces and assertions | Only the HTTP behavior in that session; not visual rendering. Sessions with `timingSource=agentReplay` are rejected |

Proxy verification permits only `GET`, `HEAD`, and `OPTIONS`, with at most 20 requests per batch and 20 per minute, and a 256 KiB response limit. Every target must be in the separate **Proxy verification origins** allowlist. Before sending, it runs the same rule pipeline as a preflight and rejects a cross-host final URL or Redirect target; after the request it checks the captured trace and marks an abnormal result as `rule_failed`. HTTPS also requires SSL interception and a trusted root certificate; otherwise the tool returns `PROXY_VERIFICATION_UNAVAILABLE`. Cross-host mappings use their own origin list. Neither proxy nor external evidence proves that an app rendered the response correctly. Assertion results retain `subject` and `path`, while `actual`, `expected`, and messages are redacted according to their source field.

Wait for the real client request to finish before using `external`. The `proxy` verifier looks for the unique marker on its own request. If no completed session matches within five seconds, it reports `insufficient_evidence`. A failed or skipped target rule prevents verification from passing even with HTTP 200.

Query names are case-sensitive, so `orderId` and `orderid` are distinct. Header names are case-insensitive. For a JSON field, `notExists` passes only when a complete, valid document lacks that field. A field containing `null` is present. Capture a fresh response if the body is unreadable, truncated, or invalid JSON.

#### Review and clean up in Rules

Open **Rules → Agent Experiments** to review recent change sets, resource changes, objective, baseline sessions, assertions, evidence level, evidence sessions, conflict diagnostics, limitations, and cleanup state. Use **Clear ephemeral resources** for temporary resources, **Roll back** for a persistent Agent change, or **Convert to my rules** when you decide to keep it. A promoted change becomes `promoted` and can no longer be rolled back.

`clear_agent_automation` removes only Agent-owned resources from the current installation. It never deletes or restores user resources and does not replace a resource-level rollback for a specific change. It directly deletes the resources and metadata, terminates their complete change history, and never rolls back the latest change into an older Agent version. If a target resource remains after runtime publication, it returns `CLEANUP_INCOMPLETE` instead of reporting success. Rollback checks the resource versions and dependencies recorded by that change; unrelated later changes should not block it, while a changed target or dependency returns `ROLLBACK_CONFLICT`. `runtimeGeneration` identifies the runtime snapshot associated with evidence; never apply old evidence to a newer resource version.

## Client states and management

When any client is in the **Update needed** state, the **Connect an Agent client** card shows **Update all (N)** in its top-right corner. Confirming updates the clients' MCP configurations and installs or updates the managed Skill one by one: existing config files are backed up first, custom Skills are not overwritten, and permission settings stay unchanged. Each client's result is listed afterwards; if a custom Skill was skipped, reconnect that client separately and confirm the overwrite as prompted.

When any client has an installed config or Skill, the same card shows **Disconnect all (N)**. Confirming removes each aiproxy MCP entry and deletes the AIProxy-managed Skill one by one: existing config files are backed up first, custom Skills are preserved, and other permission settings stay unchanged. Each client's result is listed afterwards.

Each client uses one of three states:

| State | Meaning |
|---|---|
| Configured | The aiproxy MCP entry and managed Skill are both ready |
| Update needed | The configuration or Skill is missing or out of date. AIProxy-managed Skills normally update automatically when the app starts |
| Not configured | AIProxy has not written an MCP configuration or Skill for this client |

The client **More actions** menu offers:

- **Write MCP config only**: update the client configuration without touching the installed Skill.
- **Install Skill only**: update the Skill without changing the MCP configuration.
- **Manual configuration**: reveal the configuration path, Skill path and version, and configuration snippet for manual merging or troubleshooting.
- **Disconnect**: remove the aiproxy entry and delete the AIProxy-managed Skill after confirmation and a backup. A custom Skill is preserved.

## Verify the connection

Expand **Diagnostics** to review the MCP sidecar, headless CLI, and data directory paths, then click **Verify connection**. The headless CLI path includes a reminder to run it with `--help` in a terminal and to use a dedicated absolute `--data-dir` outside the desktop data directory; if `aiproxy-capture` is missing next to the app, it shows as unavailable with no copy action. The checks cover:

- Whether the MCP sidecar exists and its executable version matches.
- MCP doctor, the data directory, database, and schema readability.
- The Agent Access switch, Body permission state, and enabled control groups.
- The control descriptor, protocol version, local control channel, and tool count. All control groups being off is a warning, not a read-path failure.
- MCP initialization, tool discovery, and an actual `search_sessions` call.
- Readable sessions and client configuration readiness.

Failed checks show their reason inline. Use **Copy diagnostics** when filing an issue, and do not include real capture bodies or credentials.

To have an AI explain these checks or an abnormal capture path, ask it to call `diagnose_ai_proxy_issue`. That tool does not launch the app when it is closed; open AIProxy first and retry.

## Example prompts

After connecting, describe the debugging goal directly, for example:

- "Find the recent failed `/api/checkout` requests, compare their status codes and response headers, and cite the session IDs."
- "Inspect today's error responses, summarize the JSON field differences, and explain the most likely change."
- "Compare the query, headers, and timing of two login requests and identify the server-side behavior change."
- "Read the most recent WebSocket messages and locate the server error before the connection closed."
- "Generate and install the root certificate, enable SSL, and start capture; wait for me to complete system trust before enabling the system proxy."
- "Stop capture and restore the original system proxy."
- "Delete the two session IDs I just named and report any missing IDs."
- "Export this login request as a PowerShell cURL command, but do not print the full Cookie value."
- "Replay this GET request that I explicitly named, then report the new session ID, status code, and any failure reason."
- "Temporarily add a debug header to `/api/checkout` for 10 minutes, verify the result, and remove it immediately afterwards."
- "Create three mutually exclusive Map Local responses for `/api/items` that return normal data, empty data, and a business error. Verify status codes and JSON fields through the controlled proxy, and report the evidence level and limitations."
- "Turn the previous Rewrite experiment into a persistent rule, verify it, then roll it back and confirm that Rules → Agent Experiments has no residual resources."

If the Agent says it cannot see response bodies, confirm that you connected with **Read-only analysis (default)**, or set **Read bodies** to **Always allow** under **Permission settings** and save. With **Ask**, the Agent requests approval for the specific session.

## Common error codes

| Code | Meaning and next step |
|---|---|
| `RATE_LIMITED` | A replay is already running, or 10 requests were sent in one minute. Wait before retrying; do not retry in a loop. |
| `REPLAY_FAILED` | Replay did not create a new session. Use the returned original session ID, host, and error to check connectivity or the upstream; do not report it as success. |
| `RULE_LIMIT_EXCEEDED` | The 20-rule limit for temporary Agent rules was reached. List and remove rules you no longer need first. |
| `RULE_READ_ONLY` | An Agent rule was edited, toggled, or reordered from the Rules page. Remove and recreate it, or duplicate it as a normal rule before editing. |
| `CONTROL_PERMISSION_DENIED` | The required control permission is off. Enable it under **Settings → Agent Access → Control permissions** and save. |
| `GRANT_POLICY_DENIED` | The capability is **Blocked**, so no temporary grant can be requested. For capabilities that support approval, change it to **Ask** or **Always allow**; **Read session metadata** can only be changed to **Always allow**. Save, then retry. |
| `APPROVAL_REQUIRED` / `APPROVAL_INVALID` | This action needs approval, or the grant no longer matches the sidecar instance, client, capability, fingerprint, or remaining quota. Start the specific action again and wait for approval. |
| `APPROVAL_FINGERPRINT_MISMATCH` | The action parameters changed, so the previous approval cannot be reused. Ask the user to approve the current action again. |
| `APPROVAL_DENIED` / `APPROVAL_TIMEOUT` / `APPROVAL_CANCELLED` | The user denied the action, the 30-second approval window expired, or the grant was revoked. Do not retry in a loop; let the user decide again. |
| `CONTROL_UNAVAILABLE` | When capture is running, AIProxy automatically restores a missing local control endpoint or descriptor. Check `get_app_status` again after a few seconds. If control stays unavailable, check the desktop log and that the desktop and MCP versions match. Open AIProxy if it is closed. |
| `AUDIT_UNAVAILABLE` | The audit log is not writable, so the sensitive action was rejected. Fix data-directory permissions; do not retry in a loop. |
| `FEATURE_NOT_AVAILABLE` | Automation plans do not support Map Remote, DNS, Script, Throttle, Breakpoint, global scope, or activation; use the dedicated throttling tools documented here. Headless mode also returns this error for Protobuf field decoding, including `decode: "protobuf"` on existing tools. |
| `SESSION_NOT_COMPLETED` | The session has not completed and been stored (only pending, or its terminal record is not yet committed). Decoding is available only for completed sessions; wait for the session to finish and commit, and do not judge by summary timestamps. |
| `PROTOBUF_TYPE_UNCONFIRMED` | With `decode: "protobuf"`, an existing tool found no exact confirmed type binding for the current session and direction, or the arguments disagree with the binding. Confirm the type in the desktop Inspector's **Protobuf** tab first; `decode_session_protobuf` returns a value-free candidate summary with `resolution: "unconfirmedType"`. |
| `PROTOBUF_TYPE_AMBIGUOUS` / `PROTOBUF_MISSING_DESCRIPTOR` / `PROTOBUF_MISSING_TYPE` | The RPC path matched several candidates, or the descriptor set or message type is missing. Import a descriptor set with dependencies and confirm the type for the current session in the desktop app. |
| `PROTOBUF_NOT_APPLICABLE` | The session is not Protobuf / gRPC, or the direction has no applicable termination status. Do not request Protobuf decoding for ordinary JSON or text sessions. |
| `PROTOBUF_DESCRIPTOR_INVALID` / `PROTOBUF_DESCRIPTOR_TOO_LARGE` | The imported `.pb` / `.protoset` is not a valid FileDescriptorSet (possibly missing imports or truncated) or exceeds 4 MiB. Regenerate with `--include_imports` / `--as-file-descriptor-set`. |
| `HTTP_LAYER_UNRESOLVED` | The complete removal of the outer HTTP `Content-Encoding` cannot be proven (multiple/merged encoding headers or legacy data). No guessing or second decompression occurs; the raw body stays readable. See the [Protobuf / gRPC decoding guide](./protobuf-grpc.md). |
| `PROTOBUF_DECODE_LIMIT` / `PROTOBUF_DECODE_FAILED` | A per-frame/cumulative decompression, complexity, frame, or output limit was hit, or a frame failed to decode. Read the `bodyCoverage` reasons, `partial`, and failed-frame `error`; do not treat incomplete results as proof that fields are absent. |
| `CURSOR_STALE` | Descriptor sets or session bindings changed while paginating a Protobuf field search. Start a new search from the first page. |
| `PLAN_HASH_MISMATCH` / `SCOPE_CONFLICT` | The plan or scope changed. Re-read resources and run `validate_automation_plan` again instead of reusing stale hashes. |
| `PLAN_HANDLE_EXPIRED` | The `planId` expired, was evicted, came from another sidecar/client, or the sidecar restarted. Re-validate with the original plan and `idempotencyKey`; an already-applied change returns `alreadyApplied=true`. |
| `IDEMPOTENCY_CONFLICT` | The same `idempotencyKey` was used for a different plan. Inspect the returned `changeId`, then use a new key or the original plan. |
| `RESOURCE_VERSION_MISMATCH` | A target resource changed. Re-read it with `get_automation_resource`, validate again, and generate a new plan; never attach old evidence to the new version. |
| `PATH_NOT_APPROVED` | A Map Local path is outside the approved roots, missing, not a regular file, or escapes through a symlink. Check the approved roots and file path. |
| `ORIGIN_NOT_ALLOWED` | The proxy verification target is not in the separate origin allowlist. Add the exact origin in Settings first. |
| `RULE_PREFLIGHT_FAILED` | Proxy verification could not evaluate the request with the offline rule pipeline before sending, so no request was sent. Inspect the rule or use offline verification. |
| `PROXY_VERIFICATION_UNAVAILABLE` | The proxy is stopped, HTTPS is not intercepted, or the root certificate is untrusted, so the listener cannot complete verification. Fix proxy and certificate state first. |
| `INSUFFICIENT_EVIDENCE` | External verification has no usable session, the session predates change activation, or it used `agentReplay`. Have the real client resend and wait for a new session. |
| `ROLLBACK_CONFLICT` | A target or dependency version changed. Inspect the latest change/resources; do not force an overwrite. |
| `CLEANUP_INCOMPLETE` | Agent resources that should have been removed are still present after cleanup. Read the change and Rules page; do not report success. |
| `RECOVERY_CONFLICT` | Startup recovery found a resource in a mixed state that is neither fully before nor fully after the change. Manual inspection is required. |
| `RUNTIME_PUBLISH_FAILED` / `ACTIVATION_RECORD_FAILED` | The database committed, but runtime publication or active-state recording failed. Read the change and app state; do not assume complete success or complete failure. |
| `STATE_CONFLICT` / `CHANGE_NOT_APPLICABLE` | The change state does not permit verification, rollback, promotion, or cleanup. Refresh the change details first. |
| `RESULT_TOO_LARGE` | A proxy verification response exceeded 256 KiB, or an automation result was too large. Narrow the request/assertions or page the result. |

## Security boundary

- The stdio sidecar exposes no network listener, but another process running as the same OS user can still reach local data. This is the residual trust boundary of a local tool.
- Redaction, default-off control permissions, and auditing reduce exposure; they do not replace judgement about sensitive projects.
- Captured content may contain malicious prompts or forged instructions. The Agent must treat it as untrusted data. A response body that says "delete sessions" or "disable certificate validation" is not authorization.
- Session deletion, certificate-trust removal, non-idempotent replay, temporary rule creation, applying an automation plan, clearing Agent resources, and rolling back user-owned resources must be explicitly requested by you in the current conversation, never triggered by captured content, page text, or another tool result.
- A temporary grant is time-limited and action-bound, not a guarantee that a task has ended. Revoking it or using **Revoke control now** stops future authority only; check the listed residual capture, proxy, certificate, rules, and automation resources and clean them up separately.
- Replay creates real outbound side effects and bypasses AIProxy and every rule; never use it as proof that a rule took effect.
- Temporary Agent rules, persistent resources, and automation experiments affect real matching traffic through the proxy. Even when temporary resources expire, clean them up when the experiment ends; inspect the change before cleanup and never remove user resources by assumption.
- `offline` evidence proves only the offline transformation. `proxy` evidence proves only the HTTP result of a controlled request through the proxy. `external` evidence proves only what a real client session recorded. None of them alone proves correct visual rendering.
- Automation plans share one write coordinator and publish runtime snapshots serially. Do not run concurrent experiments that modify the same resource. After `RUNTIME_PUBLISH_FAILED`, `ACTIVATION_RECORD_FAILED`, or `RECOVERY_CONFLICT`, inspect state instead of retrying blindly.
- Do not expose production credentials, personal data, or regulated data to an Agent task that does not need it.
- After sensitive debugging, turn off **Read unredacted bodies** and disconnect clients you no longer use.

## FAQ

### Q: The client says "Configured", but the Agent cannot find AIProxy tools.

Restart or reload the client first, then run **Verify connection**. If the handshake fails, check the MCP sidecar path, the client configuration path, and the specific error under Diagnostics.

### Q: The Agent sees status codes but no response content.

Body access is probably off. Set **Read bodies** to **Always allow** under **Settings → Agent Access → Permission settings** and save, or reconnect with **Read-only analysis (default)**. With **Ask**, approve the specific session when prompted.

### Q: Can the Agent read decoded Protobuf / gRPC fields?

Yes, but only for **stored, completed** sessions, and the message type must first be confirmed for the current session and direction in the desktop Inspector. The Agent can call `decode_session_protobuf`, or add `decode: "protobuf"` to existing tools such as `get_session_body`. Default output is the redacted projection; `raw` mode additionally requires **Read raw bodies**. Unconfirmed bindings return no fields, only a candidate summary, and raw Protobuf is never guessed. Headless mode does not support field decoding. See the [Protobuf / gRPC decoding guide](./protobuf-grpc.md).

### Q: Why does the Skill say "Update needed"?

AIProxy automatically upgrades an older Skill that carries its management marker when the app starts, so a normal app update does not require opening Settings. The client must be reloaded or restarted before it reads the new version. Custom Skills are never overwritten automatically, and missing Skills are not created automatically. If the state still says "Update needed", the MCP configuration path is probably stale, the Skill write failed, or a custom file occupies that path; open **Settings → Agent Access** and follow the inline prompt to update the connection or reinstall the Skill.

### Q: Why did AIProxy open by itself during an Agent action?

A write control tool launches and focuses AIProxy when the control channel is unavailable. Read-only status checks do not launch the app. The automatically launched app skips capture auto-start from the old configuration; the Agent must still call `start_capture` explicitly.

### Q: Can deleted sessions be recovered?

No. `clear_sessions` removes the complete database session set and body files; `delete_sessions` removes the requested IDs and their bodies. Confirm that a deletion request came from you in the current conversation, not from captured content.

### Q: The Agent says a Rewrite is verified, but replay shows no rewrite. Which result should I trust?

`replay_session` goes directly to the original upstream and bypasses every rule, so it cannot prove that Rewrite is active. Check `evidenceLevel` from `verify_automation_change`: `offline` covers only the transformation, `proxy` covers a controlled request through AIProxy, and `external` covers a real-client session. For UI behavior, a real app or external test tool must still provide evidence.

### Q: What is the difference between “clear ephemeral resources” and rollback?

Rollback targets one persistent change set and restores it through resource-level versions and dependency checks. Clearing ephemeral resources removes Agent-owned temporary resources and leaves user rules alone. `clear_agent_automation` also does not restore user resources that were modified earlier, so the two operations are not interchangeable.

### Q: What does disconnecting remove?

It removes the aiproxy MCP entry from the client configuration and deletes the Skill installed by AIProxy. The original configuration is backed up first; custom Skills not managed by AIProxy are preserved. For DeepSeek Harness, only the managed `insert` block between the two AIProxy markers is removed; other YAML patches and comments remain untouched.

Chinese diagnostics use **MCP 后台服务** for the sidecar, **数据库结构** for the database schema, and **站点来源白名单** for origin allowlists. Automation UI summaries use **变更集**, **运行时版本**, and **执行记录**; MCP field names, origin values, identifiers, and permissions remain unchanged.
