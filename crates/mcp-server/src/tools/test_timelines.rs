use aiproxy_db::test_timelines as store;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::context::AppContext;
use crate::protocol::{ToolError, ToolMeta};

#[derive(Debug, Default, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ListTestTimelinesRequest {}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ListTestMarkersRequest {
    /// Timeline id returned by create_test_timeline or list_test_timelines.
    pub timeline_id: String,
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ListTestRequestsRequest {
    /// Marker id returned by mark_test_case or list_test_case_markers.
    pub marker_id: String,
    /// Continue after the last item of the previous page.
    pub after: Option<TimelineCursor>,
    /// Page size, 1-100; default 100.
    #[schemars(range(min = 1, max = 100))]
    pub limit: Option<usize>,
}

#[derive(Debug, Clone, Deserialize, Serialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct TimelineCursor {
    /// RFC 3339 start time of the last item on the previous page.
    pub started_at: String,
    /// Session id of the last item on the previous page.
    pub id: String,
}

pub async fn list_timelines(state: &AppContext) -> Result<(Value, ToolMeta), ToolError> {
    require_read_sessions(state)?;
    require_schema(state)?;
    let items = state.with_db(store::list).await?;
    Ok((json!({ "items": items }), ToolMeta::new(false, false, None)))
}

pub async fn list_markers(
    state: &AppContext,
    request: ListTestMarkersRequest,
) -> Result<(Value, ToolMeta), ToolError> {
    require_read_sessions(state)?;
    require_schema(state)?;
    let timeline_id = request.timeline_id;
    let items = state
        .with_db(move |connection| store::markers(connection, &timeline_id))
        .await?;
    Ok((json!({ "items": items }), ToolMeta::new(false, false, None)))
}

pub async fn list_requests(
    state: &AppContext,
    request: ListTestRequestsRequest,
) -> Result<(Value, ToolMeta), ToolError> {
    require_read_sessions(state)?;
    require_schema(state)?;
    let limit = request
        .limit
        .unwrap_or(store::PAGE_SIZE)
        .clamp(1, store::PAGE_SIZE);
    let marker_id = request.marker_id;
    let after = request.after.map(|cursor| (cursor.started_at, cursor.id));
    let mut items = state
        .with_db(move |connection| {
            let cursor = after
                .as_ref()
                .map(|(started_at, id)| (started_at.as_str(), id.as_str()));
            store::requests(connection, &marker_id, cursor, limit)
        })
        .await?;
    let has_more = items.len() > limit;
    items.truncate(limit);
    let next_after = if has_more {
        items.last().map(|row| TimelineCursor {
            started_at: row.started_at.clone(),
            id: row.id.clone(),
        })
    } else {
        None
    };
    Ok((
        json!({ "items": items, "hasMore": has_more, "nextAfter": next_after }),
        ToolMeta::new(has_more, false, None),
    ))
}

fn require_read_sessions(state: &AppContext) -> Result<(), ToolError> {
    if state.config()?.permissions.read_sessions {
        return Ok(());
    }
    Err(ToolError::permission_denied(
        "Timeline reading is disabled. Enable readSessions in AIProxy Settings > Agent Access.",
    ))
}

fn require_schema(state: &AppContext) -> Result<(), ToolError> {
    if state
        .capabilities()
        .is_some_and(|capabilities| capabilities.test_timelines)
    {
        return Ok(());
    }
    Err(ToolError::new(
        "SCHEMA_INCOMPATIBLE",
        "Test timelines are unavailable until AIProxy opens the updated database schema. Open AIProxy once, then retry.",
    ))
}
