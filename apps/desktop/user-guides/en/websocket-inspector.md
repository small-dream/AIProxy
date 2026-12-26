# WebSocket Message Inspector Guide

## What it does

The WebSocket message inspector lets you view, search, and replay every frame in a WebSocket connection in real time. It supports `ws://` and `wss://` and fits debugging IM, collaborative editing, and real-time push scenarios.

## Typical uses

- **Real-time monitoring**: view all upstream and downstream messages in a connection, frame by frame
- **Protocol debugging**: troubleshoot message format and timing, confirm client/server behavior
- **Message replay**: edit and resend an existing message to test the server's response to different content
- **Active injection**: send custom messages on a live connection to simulate client or server behavior

## Where to find it

1. Open AIProxy and start the proxy
2. Find a WebSocket session in the left session list (it has a WebSocket icon; the protocol shows as `ws` or `wss`)
3. Click the session — the **Messages** tab appears in the Response area of the right inspector
4. Click **Messages** to enter the inspector

## Message list

When you open the Messages tab, AIProxy subscribes to live frames and loads the **first 500 stored frames** from the database. Choose **Retry** if either step fails. The list holds up to **10,000 frames** with an estimated payload limit of **64 MiB**, even while history is loading or the window is hidden. A notice appears when frames are omitted.

The left list shows the loaded frames. Each row has:

| Column | Description |
|---|---|
| Time | The frame's capture time |
| Type tag | The frame's opcode (text, binary, close, ping, pong) |
| Content preview | First 60 chars for text frames; size for binary frames |
| Size | Frame payload bytes |
| Truncated chip | Shown when reassembly hit the 20 MiB capture cap (see below) |
| ▶ button | Replay (on active connections, shown on any frame with readable text — text frames and close frames carrying a reason) |

Click any row to see that frame's details on the right.

### Direction filter

Filter by direction using the top tabs:

| Option | Description |
|---|---|
| All | Show all messages |
| Sent (↑) | Only client → server messages |
| Received (↓) | Only server → client messages |

### Type filter

Filter by opcode using the second tab set:

| Option | Description |
|---|---|
| All | All types |
| Text | Text frames (including continuation frames) |
| Binary | Binary frames |
| Control | Control frames (close, ping, pong) |

### Search

Type a keyword in the search box to filter the currently loaded messages in real time. Search matches both message content (`payloadText`) and opcode. Note it only covers the loaded window described above — not the full database history of a long session.

Direction, type, and search filters combine. If the active filters hide the currently selected message, the detail pane clears its selection and shows a filtered-empty state with a **Clear filters** action; a hidden message never stays in the detail pane. Use `Tab` to enter the message list, `↑`/`↓` and `Home`/`End` to move the active option (including while virtualized), and `Enter`/`Space` to select it. Replay and copy controls remain keyboard accessible.

### Oversized messages

A single WebSocket message is reassembled from its frames up to **20 MiB**; larger messages keep only the first 20 MiB. Those rows show a **Truncated** chip in the list, and the detail panel explains that only a prefix of the original payload was captured.

## Message detail

With a message selected, the right detail panel shows:

- **Frame meta card**: direction, opcode, FIN flag, timestamp, payload size
- **Format switch**: three display formats
  - **Text**: raw text
  - **JSON**: auto-detect and pretty-print JSON (only for JSON content)
  - **Hex**: hex dump view
- **Copy button**: copy the current format's content to the clipboard; a **Copied** message appears only after the clipboard write succeeds, while a missing or denied clipboard shows **Copy failed**

### Large frames in Hex view

For large frames the Hex view is display-budgeted: it formats and renders only the first **512 KiB** (32,768 lines) inside a virtual window and shows a notice with the displayed/total line counts. The **Copy** button still copies the complete hex payload of the frame on demand: the dump is generated in chunks with event-loop yields between them, the button stays disabled while it runs, and the UI never freezes for long; JSON and Text views are not truncated by the Hex display budget.

## Connection status

The top-right of the message panel shows the current connection status:

- 🟢 **Active**: the WebSocket is still running; you can send messages
- ⚪ **Closed**: the connection is closed; Compose and Replay are unavailable

- **Unknown** means AIProxy is checking the connection or could not subscribe to status updates. You can still read loaded messages. Sending and replay are disabled. If the status stays unknown, reopen the Messages tab.

## Replay

On an active connection you can replay an existing text message:

1. Find the message to replay in the list
2. Click the **▶** button on its row
3. The bottom compose panel auto-expands, pre-filled with that message's direction and content
4. Edit the content as needed
5. Click **Send**

Replayed messages are injected into the real connection through the proxy; the server treats them like normal messages. Injected messages also appear in the list, tagged `clientToServer` or `serverToClient`.

## Compose a custom message

Besides replaying, you can write a brand-new message and send it on a live connection:

1. Click the **✉** (Compose) button at the top-right of the message panel
2. The compose panel opens at the bottom. If space is tight, scroll within the message pane to reach all controls.
3. Choose the direction:
   - **Send to Server**: simulate a client message to the server
   - **Send to Client**: simulate a server message to the client
4. Choose the opcode: Text (default), Ping, Pong
5. Type the message content in the text box
6. Click **Send**

Notes:

- The Compose button is available only when the connection is "Active"
- Sent messages appear in the list immediately
- A send failure shows an error

## How it works

1. AIProxy intercepts WebSocket upgrades (`Upgrade: websocket`) inside HTTP/HTTPS requests
2. The proxy connects upstream, completes the handshake, and enters a bidirectional frame-relay mode
3. Each frame is parsed to extract direction, opcode, and payload, stored to the database, and pushed to the front end in real time
4. Active connections register into a global `WsConnectionRegistry`; the front end queries the registry for status
5. Replayed/injected messages enter the relay loop through an internal channel and are forwarded to the target direction like normal frames

This means:

- The proxy does not modify WebSocket message content — it only passes through and records
- The relay implements no WebSocket extensions (such as `permessage-deflate`), so it never advertises them to the upstream: every session stays on uncompressed frames, which is what lets each frame be parsed and recorded
- Binary frames store only their size, not their actual content (to save storage)
- Injected messages are transparent to the server/client and indistinguishable from normal messages
- If no frame arrives for 5 minutes, the proxy closes the connection; a frame that stops mid-delivery must finish within 30 seconds or the connection is closed too. These timeouts keep dead connections from lingering forever.

## Supported protocols

| Protocol | Description |
|---|---|
| `ws://` | Plain WebSocket; intercepted via HTTP upgrade |
| `wss://` | Encrypted WebSocket; intercepted after HTTPS MITM decryption |

Prerequisite: `wss://` requires AIProxy's root CA certificate to be installed and trusted.

## FAQ

### Q: Why do some messages show only a size and no content?

Binary frames (opcode: binary) don't store their actual payload — only the byte count. To inspect binary content, consider converting the binary protocol to text with another tool.

### Q: The Compose button is grayed out?

Compose and Replay are available only while the WebSocket is "Active". If the connection is closed (status indicator is gray), these buttons disable automatically. Refresh the page to re-establish the WebSocket and try again.

### Q: Do replayed messages appear in the list?

Yes. All injected messages appear in the list through the normal capture flow; you can inspect their content and metadata like any other message.

### Q: Can I change a replayed message's direction?

Yes. In the compose panel opened by Replay, you can switch the direction to "Send to Server" or "Send to Client".

### Q: Does the search box only search the currently shown messages?

Search covers the stored and live frames still in the panel. Omitted frames do not appear in search results.

### Q: Why did my long-lived connection get disconnected?

The proxy enforces idle timeouts to keep dead connections from lingering: if no frame arrives for 5 minutes the connection is closed, and a frame that stops mid-delivery must complete within 30 seconds. Keepalives (ping frames) from either side prevent the idle close.

### Q: How do I identify a WebSocket session in the list?

A WebSocket session has a WebSocket icon (droplet shape) in the session tree, the protocol column shows `ws` or `wss`, and the status code is `101` (Switching Protocols). You can also identify it by `responseMimeType: "websocket"`.
