use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Deserialize, Serialize, PartialEq, Eq, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct CreateTestTimelineParams {
    /// Human-readable run name.
    pub name: String,
    /// Optional caller-generated ID. Reuse for a safe retry.
    pub timeline_id: Option<String>,
}

#[derive(Debug, Clone, Deserialize, Serialize, PartialEq, Eq, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct MarkTestCaseParams {
    /// ID returned by create_test_timeline.
    pub timeline_id: String,
    /// Label shown beside this capture window, for example "DL-CD-02 / cold".
    pub case_name: String,
    /// Optional caller-generated ID. Reuse for a safe retry.
    pub marker_id: Option<String>,
    /// Optional stable key shared by every launch of the same case.
    pub case_id: Option<String>,
    /// Optional launch label, for example "cold" or "warm".
    pub launch: Option<String>,
    /// Optional app or build identifier for this launch.
    pub app: Option<String>,
    /// Optional free-form note written back to the caller's checklist.
    pub note: Option<String>,
}

#[derive(Debug, Clone, Deserialize, Serialize, PartialEq, Eq, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct FinishTestTimelineParams {
    /// ID returned by create_test_timeline.
    pub timeline_id: String,
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{ControlOperation, ControlPermission};

    #[test]
    fn timeline_writes_use_capture_control_permission() {
        let operations = [
            ControlOperation::CreateTestTimeline(CreateTestTimelineParams {
                name: "run".into(),
                timeline_id: None,
            }),
            ControlOperation::MarkTestCase(MarkTestCaseParams {
                timeline_id: "run".into(),
                case_name: "TMT".into(),
                marker_id: None,
                case_id: None,
                launch: None,
                app: None,
                note: None,
            }),
            ControlOperation::FinishTestTimeline(FinishTestTimelineParams {
                timeline_id: "run".into(),
            }),
        ];
        for operation in operations {
            assert!(operation.is_write());
            assert_eq!(
                operation.required_permissions(),
                vec![ControlPermission::ControlCapture]
            );
        }
    }
}
