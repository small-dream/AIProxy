# API Collections & Environments Guide

Collections let you save, group, and reuse common HTTP requests without retyping them. Combined with environment variables, you can switch between Dev / Staging / Prod without changing the requests themselves.

Comparable to Postman's Collection feature, AIProxy's unique advantage is that you can **save requests to a collection directly from captured traffic**.

## Typical uses

- **API debugging**: save a project's common APIs as a collection and debug them repeatedly
- **Multi-environment switching**: switch the same set of requests between dev / test / prod in one click
- **Team collaboration**: export a collection config to share with teammates
- **Reuse from captures**: save captured requests straight into a collection, skipping manual construction

## Where to find it

1. Open AIProxy
2. Click **Collections** in the left nav

## Page layout

The Collections page uses a two-pane layout:

- **Left pane**: the collection / folder / request tree, with a search box on top and an environment selector at the bottom
- **Right pane**: the request editor (name, description, method, URL, headers, body) + response preview

## Create collections & folders

### Create a top-level collection

1. Click the **New Collection** icon in the left-pane header
2. Enter a collection name, e.g. `User API`
3. Confirm

### Create a subfolder or request

1. Hover over a collection or folder row, or press Tab to focus the **+** button on the right
2. Click **+** or press Enter on the button to open the menu
3. Choose **New Folder** or **New Request**
4. For a folder, enter the name and confirm

Folders support unlimited nesting for organizing large API sets.

## Rearrange the tree by drag & drop

Both folders and request items support dragging to reorganize.

### How

1. In the left tree, press and hold a folder or item and move it slightly (>4 px) to start dragging
2. While dragging, other rows show blue hints:
   - A thin blue line at a row's top/bottom edge → drop to **insert at that position** (same level, before/after)
   - A full blue highlight on the row → drop **into that folder** (as its child)
3. Drag an item to the middle of a folder → move it into that folder
4. Drag a folder to the middle of another → become its child; drag to its top/bottom edge → become a sibling

If you hover over the middle of a collapsed folder for more than half a second, the folder auto-expands so you can reach nested levels.

### Limits

- **You cannot move a folder into its own descendant** (no cycles); no drop indicator appears in that case
- **Request items can't be siblings of folders** (items live inside folders); dragging to a folder's top/bottom edge shows no indicator
- When the tree is empty, the first root folder is still created via the **+** button at the top-left

### Failure feedback

If the server rejects the move (e.g. a system error or concurrency conflict), the UI rolls back to the pre-drag state and shows a toast.

## Save requests to a collection

### Create a request on the Collections page

1. Hover a collection / folder and use the **+** → **New Request** menu item — or select a collection and click **New Request** in the right-pane empty state
2. The right pane clears the editor into new-request mode
3. Fill in name, description (optional), method, URL, headers, body
4. Click **Save as New**

### Save from captured traffic (highlight feature)

1. Open the **Sessions** page
2. Find the request to save
3. Right-click it → **Save to Collection**
4. Pick the target collection in the dialog
5. Optionally rename the request and confirm

The system auto-detects method, URL, headers, and body, and infers a body type from the `Content-Type`: JSON becomes raw/JSON, parseable form data becomes URL-encoded fields, anything else (including multipart) is kept as a **raw text body** — multipart file attachments themselves are not captured; re-attach files after saving if needed.

## Edit and send requests in a collection

1. Click a collection or request in the left tree; the editor loads it in the right pane
2. Edit name, description, URL, headers, or body — form-data bodies support **Attach file**, same as [Compose](./compose.md)
3. Click **Send**
4. The response appears in the lower half of the right pane

The left-pane search box filters the tree by collection, folder, or request name while keeping the hierarchy visible.

### Update a saved request

After editing, click **Update** to overwrite the original. To keep the original and save a copy, click **Save as New**.

## Environment variables

Environment variables let you avoid editing URL, token, and other values one by one when switching environments (dev / test / prod).

### Variable syntax

Wrap the variable name in double braces inside URL, Headers, or Body:

```
https://{{baseUrl}}/api/users
Authorization: Bearer {{token}}
```

### Create an environment

1. At the bottom of the Collections left pane, click the **gear** icon next to the environment selector
2. In the environment-management dialog, click **New Environment**
3. Enter a name, e.g. `Development`

### Add variables

1. Click the environment to edit on the left of the dialog
2. A variable-editing table appears on the right
3. Click **Add Variable** to add a row
4. Fill in Key and Value
5. After editing, the system auto-saves after 500 ms

| Column | Description |
|---|---|
| Enabled toggle | Whether the variable is active |
| Key | The variable name; referenced in requests as `{{key}}` |
| Value | The variable value; replaces `{{key}}` when sending |
| Delete | Delete the variable |

### Switch environments

1. In the environment selector at the bottom of the Collections left pane
2. Pick the environment to use
3. When sending a request, that environment's variable values are used

When you haven't selected an environment, the selector shows **No Environment**. Only global variables apply.

### Global variables

Global variables are bound to no environment and apply under all environments.

Use cases:

- Cross-environment values (e.g. `apiVersion = v1`)
- A fallback for environment variables

**Precedence**: environment variables > global variables. If both define the same name, the environment value wins.

### Disable a variable

Toggle the switch on the left of a variable row to disable it. When disabled:

- It no longer participates in substitution
- The corresponding `{{key}}` in requests is left as-is

## Variable substitution scope

Substitution applies to:

- URL: `https://{{baseUrl}}/api/users`
- Header values: `Authorization: Bearer {{token}}`
- Header names: supported (rarely used)
- Raw Body: `{ "userId": "{{userId}}" }`
- FormData field names and values
- URL-encoded field names and values

Unmatched variables (e.g. `{{missing}}` not defined in the environment) are left as-is, with no error.

## Environment-selection persistence

The active environment is saved automatically and restored on the next launch — and the selection is **shared with [Compose](./compose.md)**, whose toolbar selector shows the same environment.

## FAQ

### Q: Why wasn't a variable replaced after sending?

Check:

1. Whether the environment selector has the right environment
2. Whether the variable is **enabled** (the left toggle is on)
3. Whether the variable Key exactly matches the `{{key}}` in the request (case-sensitive)
4. For a global variable, confirm it exists and is enabled under "Global Variables"

### Q: When an environment and a global share a name, which wins?

The environment variable wins. If the current environment defines `baseUrl`, that value is used even if a global `baseUrl` exists.

### Q: Can I disable an environment but keep globals?

Yes. Switch the selector to **No Environment**; only global variables apply then.

### Q: Does deleting an environment delete its variables?

Yes. Deleting an environment cascades to delete all its variables; this is irreversible.

### Q: What value types are supported?

All variable values are strings. Numbers, booleans, etc. are stored as strings (e.g. `"true"`, `"123"`) and substituted as strings at send time.

### Q: Are FormData and URL-encoded variables substituted?

Yes. You can use `{{variable}}` syntax in both field names and values of FormData and URL-encoded bodies.

### Q: Can I send a request saved from a capture directly?

Yes. A request saved from Sessions via right-click can be sent directly from the Collections page; the active environment's variables are substituted automatically.
