use super::common::AppState;
use aiproxy_agent_control::{
    ControlError, CreateTestTimelineParams, FinishTestTimelineParams, MarkTestCaseParams,
};
use aiproxy_db::{test_timelines as store, DbError};
use chrono::Utc;

fn storage_error(error: DbError) -> ControlError {
    let code = match &error {
        DbError::Validation(_) => "INVALID_ARGUMENT",
        DbError::NotFound { .. } => "NOT_FOUND",
        _ => "INTERNAL_ERROR",
    };
    ControlError::new(code, error.to_string())
}

fn id(value: Option<String>) -> Result<String, ControlError> {
    match value {
        None => Ok(uuid::Uuid::new_v4().to_string()),
        Some(s)
            if !s.is_empty()
                && s.len() <= 128
                && s.bytes()
                    .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_')) =>
        {
            Ok(s)
        }
        Some(_) => Err(ControlError::new(
            "INVALID_ARGUMENT",
            "IDs must contain 1–128 ASCII letters, digits, hyphens or underscores",
        )),
    }
}

/// Create a test timeline through the desktop control channel. The MCP sidecar
/// is read-only, so every timeline write is executed here.
pub(crate) fn create(
    state: &AppState,
    input: CreateTestTimelineParams,
) -> Result<store::TestTimeline, ControlError> {
    let id = id(input.timeline_id)?;
    let conn = state
        .lock_db_for_ipc()
        .map_err(|e| ControlError::new("DB_POISONED", e))?;
    store::create(&conn, &id, &input.name, Utc::now().timestamp_millis()).map_err(storage_error)
}

pub(crate) fn mark(
    state: &AppState,
    input: MarkTestCaseParams,
) -> Result<store::CaseMarker, ControlError> {
    let MarkTestCaseParams {
        timeline_id,
        case_name,
        marker_id,
        case_id,
        launch,
        app,
        note,
    } = input;
    let marker_id = id(marker_id)?;
    let timeline_id = id(Some(timeline_id))?;
    let metadata = store::MarkerMetadata {
        case_id,
        launch,
        app,
        note,
    };
    let mut conn = state
        .lock_db_for_ipc()
        .map_err(|e| ControlError::new("DB_POISONED", e))?;
    store::mark(
        &mut conn,
        &marker_id,
        &timeline_id,
        &case_name,
        metadata,
        Utc::now().timestamp_millis(),
    )
    .map_err(storage_error)
}

pub(crate) fn finish(
    state: &AppState,
    input: FinishTestTimelineParams,
) -> Result<store::TestTimeline, ControlError> {
    let timeline_id = id(Some(input.timeline_id))?;
    let conn = state
        .lock_db_for_ipc()
        .map_err(|e| ControlError::new("DB_POISONED", e))?;
    store::finish(&conn, &timeline_id, Utc::now().timestamp_millis()).map_err(storage_error)
}
