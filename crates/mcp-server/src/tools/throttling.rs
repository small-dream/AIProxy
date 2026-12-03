use aiproxy_agent_control::ControlOperation;

use crate::context::AppContext;
use crate::control_client::{call_control, ControlCaller};
use crate::protocol::{ToolError, ToolMeta};

use super::control::{ensure_audit, ensure_permission, ToolResult};

pub(crate) async fn control_throttling(
    state: &AppContext,
    operation: ControlOperation,
    caller: ControlCaller<'_>,
) -> ToolResult {
    let config = state.config()?;
    ensure_permission(&config, &operation)?;

    match &operation {
        ControlOperation::GetThrottleStatus(params) => {
            if let Some(id) = &params.workspace_id {
                validate_id(id, "workspaceId")?;
            }
        }
        ControlOperation::SetThrottleProfile(params) => {
            validate_id(&params.workspace_id, "workspaceId")?;
            params.validate().map_err(ToolError::invalid)?;
            if let Some(id) = &params.profile_id {
                validate_id(id, "profileId")?;
            }
        }
        ControlOperation::SetThrottleEndpoint(params) => {
            validate_id(&params.workspace_id, "workspaceId")?;
            params.validate().map_err(ToolError::invalid)?;
            if !url::Url::parse(&params.url).is_ok_and(|url| url.has_host()) {
                return Err(ToolError::invalid(
                    "url must have a valid hostname and port.",
                ));
            }
        }
        _ => return Err(ToolError::invalid("Expected a throttling operation.")),
    }
    let write = operation.is_write();
    if write {
        ensure_audit(state)?;
    }
    let data = call_control(&state.paths, operation, write, caller).await?;
    Ok((data, ToolMeta::new(false, false, None)))
}

fn validate_id(value: &str, field: &str) -> Result<(), ToolError> {
    if value.trim().is_empty() || value.len() > 128 {
        return Err(ToolError::invalid(format!("{field} must be 1-128 bytes.")));
    }
    Ok(())
}
