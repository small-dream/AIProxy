use std::collections::HashSet;
use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};

use aiproxy_db::body_store::BodyStore;
use aiproxy_db::capture_runs::{self, CaptureRunRow, RUN_STATUS_COMPLETED};
use aiproxy_db::connection::open_read_only_database;
use aiproxy_db::rusqlite::{Connection, OptionalExtension};
use aiproxy_mcp::AppPaths;
use aiproxy_verification::{
    evaluate_assertion as evaluate_shared_assertion, resolve_json_path,
    validate_assertion as validate_shared_assertion, Assertion as SharedAssertion,
    ComparisonPolicy, ExpectedValue, Operator, PathCapability, PathResolution, ReasonCode, Subject,
    Verdict,
};
use base64::Engine;
use chrono::Utc;
use serde::{Deserialize, Deserializer, Serialize};
use serde_json::Value;

const CHECK_SCHEMA_VERSION: u32 = 1;
const REPORT_SCHEMA_VERSION: u32 = 1;
const MAX_CHECK_FILE_BYTES: u64 = 1024 * 1024;
const MAX_JSON_BODY_BYTES: u64 = 20 * 1024 * 1024;

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct CheckFile {
    schema_version: u32,
    cases: Vec<CheckCase>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct CheckCase {
    id: String,
    #[serde(default)]
    name: Option<String>,
    status: CaseStatus,
    steps: Vec<CheckStep>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
enum CaseStatus {
    Draft,
    Confirmed,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct CheckStep {
    id: String,
    request: RequestSelector,
    assertions: Vec<Assertion>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct RequestSelector {
    method: String,
    host: String,
    path: String,
    #[serde(default)]
    occurrence: Option<u32>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(
    tag = "type",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
enum Assertion {
    Status {
        id: String,
        equals: u16,
    },
    JsonPath {
        id: String,
        path: String,
        #[serde(default, deserialize_with = "deserialize_present")]
        equals: Option<Value>,
        #[serde(default)]
        exists: Option<bool>,
    },
    DurationMs {
        id: String,
        #[serde(default)]
        at_least: Option<u64>,
        #[serde(default)]
        at_most: Option<u64>,
    },
}

impl Assertion {
    fn id(&self) -> &str {
        match self {
            Self::Status { id, .. } | Self::JsonPath { id, .. } | Self::DurationMs { id, .. } => id,
        }
    }

    fn kind(&self) -> &'static str {
        match self {
            Self::Status { .. } => "status",
            Self::JsonPath { .. } => "jsonPath",
            Self::DurationMs { .. } => "durationMs",
        }
    }
}

fn deserialize_present<'de, D>(deserializer: D) -> Result<Option<Value>, D::Error>
where
    D: Deserializer<'de>,
{
    Value::deserialize(deserializer).map(Some)
}

fn valid_identifier(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 128
        && value
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.'))
}

fn load_check(path: &Path) -> Result<CheckFile, String> {
    let metadata =
        fs::metadata(path).map_err(|error| format!("read check file metadata: {error}"))?;
    if metadata.len() > MAX_CHECK_FILE_BYTES {
        return Err(format!("check file exceeds {MAX_CHECK_FILE_BYTES} bytes"));
    }
    let bytes = fs::read(path).map_err(|error| format!("read check file: {error}"))?;
    let parsed: CheckFile =
        serde_json::from_slice(&bytes).map_err(|error| format!("parse check file: {error}"))?;
    validate_check(&parsed)?;
    Ok(parsed)
}

fn validate_check(check: &CheckFile) -> Result<(), String> {
    if check.schema_version != CHECK_SCHEMA_VERSION {
        return Err(format!(
            "unsupported check schemaVersion {}; expected {CHECK_SCHEMA_VERSION}",
            check.schema_version
        ));
    }
    let mut case_ids = HashSet::new();
    for case in &check.cases {
        if !valid_identifier(&case.id) {
            return Err(format!(
                "case id '{}' must use 1-128 ASCII letters, digits, '-', '_' or '.'",
                case.id
            ));
        }
        if !case_ids.insert(case.id.as_str()) {
            return Err(format!("duplicate case id '{}'", case.id));
        }
        let mut step_ids = HashSet::new();
        for step in &case.steps {
            if !valid_identifier(&step.id) {
                return Err(format!(
                    "step id '{}' in case '{}' has invalid characters",
                    step.id, case.id
                ));
            }
            if !step_ids.insert(step.id.as_str()) {
                return Err(format!(
                    "duplicate step id '{}' in case '{}'",
                    step.id, case.id
                ));
            }
            if !matches!(
                step.request.method.as_str(),
                "GET" | "POST" | "PUT" | "PATCH" | "DELETE" | "HEAD" | "OPTIONS"
            ) {
                return Err(format!(
                    "step '{}/{}' must use an uppercase HTTP method",
                    case.id, step.id
                ));
            }
            if step.request.host.is_empty()
                || step.request.host.len() > 253
                || step
                    .request
                    .host
                    .chars()
                    .any(|value| value.is_whitespace() || value.is_control() || value == '/')
            {
                return Err(format!(
                    "step '{}/{}' must name an exact host without a scheme or path",
                    case.id, step.id
                ));
            }
            if !step.request.path.starts_with('/')
                || step.request.path.len() > 8192
                || step.request.path.chars().any(char::is_control)
            {
                return Err(format!(
                    "step '{}/{}' path must start with '/' and fit within 8192 characters",
                    case.id, step.id
                ));
            }
            if step.request.occurrence == Some(0) {
                return Err(format!(
                    "step '{}/{}' occurrence starts at 1",
                    case.id, step.id
                ));
            }
            let mut assertion_ids = HashSet::new();
            for assertion in &step.assertions {
                if !valid_identifier(assertion.id()) {
                    return Err(format!(
                        "assertion id '{}' in step '{}/{}' has invalid characters",
                        assertion.id(),
                        case.id,
                        step.id
                    ));
                }
                if !assertion_ids.insert(assertion.id()) {
                    return Err(format!(
                        "duplicate assertion id '{}' in step '{}/{}'",
                        assertion.id(),
                        case.id,
                        step.id
                    ));
                }
                validate_assertion(assertion).map_err(|message| {
                    format!(
                        "assertion '{}/{}/{}': {message}",
                        case.id,
                        step.id,
                        assertion.id()
                    )
                })?;
            }
        }
    }
    Ok(())
}

fn validate_assertion(assertion: &Assertion) -> Result<(), String> {
    if let Assertion::JsonPath { equals, exists, .. } = assertion
        && equals.is_none() == exists.is_none()
    {
        return Err("specify exactly one of equals or exists".into());
    }
    let shared =
        shared_assertion(assertion).ok_or_else(|| "invalid jsonPath assertion".to_string())?;
    validate_shared_assertion(
        &shared,
        ComparisonPolicy::CliV1,
        PathCapability::CliJsonPath,
    )
    .map_err(|error| error.0)
}

fn shared_assertion(assertion: &Assertion) -> Option<SharedAssertion> {
    match assertion {
        Assertion::Status { id, equals } => Some(SharedAssertion {
            id: id.clone(),
            subject: Subject::Status,
            path: None,
            operator: Operator::Equals,
            expected: ExpectedValue::present(Value::from(*equals)),
        }),
        Assertion::DurationMs {
            id,
            at_least,
            at_most,
        } => Some(SharedAssertion {
            id: id.clone(),
            subject: Subject::DurationMs,
            path: None,
            operator: Operator::DurationRange {
                at_least: *at_least,
                at_most: *at_most,
            },
            expected: ExpectedValue::Absent,
        }),
        Assertion::JsonPath {
            id,
            path,
            equals,
            exists,
        } => {
            let (operator, expected) = match (equals, exists) {
                (Some(value), None) => (Operator::Equals, ExpectedValue::present(value.clone())),
                (None, Some(true)) => (Operator::Exists, ExpectedValue::Absent),
                (None, Some(false)) => (Operator::NotExists, ExpectedValue::Absent),
                _ => return None,
            };
            Some(SharedAssertion {
                id: id.clone(),
                subject: Subject::ResponseBody,
                path: Some(path.clone()),
                operator,
                expected,
            })
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
enum Outcome {
    Passed,
    Failed,
    Indeterminate,
    Error,
}

impl Outcome {
    fn exit_code(self) -> i32 {
        match self {
            Self::Passed => 0,
            Self::Failed | Self::Indeterminate => 1,
            Self::Error => 3,
        }
    }
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct VerificationReport {
    schema_version: u32,
    generated_at: String,
    run_id: String,
    outcome: Outcome,
    #[serde(skip_serializing_if = "Option::is_none")]
    reason_code: Option<String>,
    cases: Vec<CaseReport>,
    summary: Summary,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct CaseReport {
    id: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    name: Option<String>,
    status: String,
    outcome: Outcome,
    #[serde(skip_serializing_if = "Option::is_none")]
    reason_code: Option<&'static str>,
    steps: Vec<StepReport>,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct StepReport {
    id: String,
    request: RequestReport,
    outcome: Outcome,
    #[serde(skip_serializing_if = "Option::is_none")]
    reason_code: Option<&'static str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    session_id: Option<String>,
    assertions: Vec<AssertionReport>,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct RequestReport {
    method: String,
    host: String,
    path: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    occurrence: Option<u32>,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct AssertionReport {
    id: String,
    #[serde(rename = "type")]
    kind: &'static str,
    outcome: Outcome,
    #[serde(skip_serializing_if = "Option::is_none")]
    reason_code: Option<&'static str>,
    message: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    actual: Option<Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    expected: Option<Value>,
}

#[derive(Debug, Default, Serialize)]
#[serde(rename_all = "camelCase")]
struct Summary {
    cases: usize,
    passed_cases: usize,
    failed_cases: usize,
    indeterminate_cases: usize,
    assertions: usize,
    passed_assertions: usize,
    failed_assertions: usize,
    indeterminate_assertions: usize,
}

#[derive(Debug)]
struct Candidate {
    session_id: String,
    status_code: u16,
    duration_ms: u64,
}

fn empty_report(run_id: &str, outcome: Outcome, reason: Option<&str>) -> VerificationReport {
    VerificationReport {
        schema_version: REPORT_SCHEMA_VERSION,
        generated_at: Utc::now().to_rfc3339(),
        run_id: run_id.to_owned(),
        outcome,
        reason_code: reason.map(str::to_owned),
        cases: Vec::new(),
        summary: Summary::default(),
    }
}

fn verification_report(
    conn: &Connection,
    paths: &AppPaths,
    run: &CaptureRunRow,
    check: CheckFile,
) -> VerificationReport {
    let mut cases = Vec::with_capacity(check.cases.len());
    for case in check.cases {
        cases.push(evaluate_case(conn, run, &case, &check_bodies(paths)));
    }
    let summary = summarize(&cases);
    let any_confirmed = cases.iter().any(|case| case.status == "confirmed");
    let (outcome, reason) = if !any_confirmed || summary.assertions == 0 {
        (Outcome::Failed, Some("NO_CONFIRMED_ASSERTIONS"))
    } else if summary.failed_assertions > 0 || summary.failed_cases > 0 {
        (Outcome::Failed, Some("ASSERTIONS_FAILED"))
    } else if summary.indeterminate_assertions > 0 || summary.indeterminate_cases > 0 {
        (Outcome::Indeterminate, Some("EVIDENCE_INCOMPLETE"))
    } else {
        (Outcome::Passed, None)
    };
    VerificationReport {
        schema_version: REPORT_SCHEMA_VERSION,
        generated_at: Utc::now().to_rfc3339(),
        run_id: run.id.clone(),
        outcome,
        reason_code: reason.map(str::to_owned),
        cases,
        summary,
    }
}

fn check_bodies(paths: &AppPaths) -> BodyStore {
    BodyStore::new(paths.body_dir.clone())
}

fn evaluate_case(
    conn: &Connection,
    run: &CaptureRunRow,
    case: &CheckCase,
    bodies: &BodyStore,
) -> CaseReport {
    if case.status == CaseStatus::Draft {
        return CaseReport {
            id: case.id.clone(),
            name: case.name.clone(),
            status: "draft".into(),
            outcome: Outcome::Failed,
            reason_code: Some("CASE_NOT_CONFIRMED"),
            steps: Vec::new(),
        };
    }
    let mut steps = Vec::new();
    for step in &case.steps {
        steps.push(evaluate_step(conn, run, step, bodies));
    }
    let assertions: Vec<&AssertionReport> = steps
        .iter()
        .flat_map(|step| step.assertions.iter())
        .collect();
    let passed = assertions
        .iter()
        .filter(|item| item.outcome == Outcome::Passed)
        .count();
    let failed = assertions
        .iter()
        .filter(|item| item.outcome == Outcome::Failed)
        .count();
    let indeterminate = assertions
        .iter()
        .filter(|item| item.outcome == Outcome::Indeterminate)
        .count();
    let (outcome, reason) = if steps
        .iter()
        .any(|step| step.reason_code == Some("CASE_HAS_NO_ASSERTIONS"))
    {
        (Outcome::Failed, Some("NO_CONFIRMED_ASSERTIONS"))
    } else if failed > 0
        || steps
            .iter()
            .any(|step| step.outcome == Outcome::Failed && step.assertions.is_empty())
    {
        (Outcome::Failed, Some("ASSERTIONS_FAILED"))
    } else if indeterminate > 0 {
        (Outcome::Indeterminate, Some("EVIDENCE_INCOMPLETE"))
    } else if passed == 0 {
        (Outcome::Failed, Some("NO_CONFIRMED_ASSERTIONS"))
    } else {
        (Outcome::Passed, None)
    };
    CaseReport {
        id: case.id.clone(),
        name: case.name.clone(),
        status: "confirmed".into(),
        outcome,
        reason_code: reason,
        steps,
    }
}

fn evaluate_step(
    conn: &Connection,
    run: &CaptureRunRow,
    step: &CheckStep,
    bodies: &BodyStore,
) -> StepReport {
    let request = RequestReport {
        method: step.request.method.clone(),
        host: step.request.host.clone(),
        path: step.request.path.clone(),
        occurrence: step.request.occurrence,
    };
    if step.assertions.is_empty() {
        return StepReport {
            id: step.id.clone(),
            request,
            outcome: Outcome::Failed,
            reason_code: Some("CASE_HAS_NO_ASSERTIONS"),
            session_id: None,
            assertions: Vec::new(),
        };
    }
    let candidates = match load_candidates(conn, &run.id, &step.request) {
        Ok(candidates) => candidates,
        Err(error) => {
            return step_without_evidence(
                step,
                request,
                Outcome::Indeterminate,
                "EVIDENCE_QUERY_FAILED",
                format!("The run evidence could not be queried: {error}"),
            );
        }
    };
    let candidate = match choose_candidate(candidates, step.request.occurrence) {
        Ok(candidate) => candidate,
        Err((outcome, reason, message)) => {
            return step_without_evidence(step, request, outcome, reason, message);
        }
    };
    match rule_intervention(conn, &candidate.session_id) {
        Ok(Some(false)) => {}
        Ok(Some(true)) => {
            return step_without_evidence(
                step,
                request,
                Outcome::Indeterminate,
                "RULE_INTERVENTION",
                "This session ran a rewrite or map rule and cannot be a clean baseline.".into(),
            );
        }
        Ok(None) => {
            return step_without_evidence(
                step,
                request,
                Outcome::Indeterminate,
                "RULE_EVIDENCE_UNAVAILABLE",
                "Rule evidence is unavailable. Start a new run to verify a clean baseline.".into(),
            );
        }
        Err(error) => {
            return step_without_evidence(
                step,
                request,
                Outcome::Indeterminate,
                "EVIDENCE_QUERY_FAILED",
                format!("Rule traces could not be checked: {error}"),
            );
        }
    }
    let mut parsed_body: Option<Result<Value, &'static str>> = None;
    let mut assertions = Vec::with_capacity(step.assertions.len());
    for assertion in &step.assertions {
        assertions.push(match assertion {
            Assertion::Status { id, equals } => {
                status_assertion_report(id, *equals, candidate.status_code)
            }
            Assertion::DurationMs {
                id,
                at_least,
                at_most,
            } => duration_assertion_report(id, *at_least, *at_most, candidate.duration_ms),
            Assertion::JsonPath {
                id,
                path,
                equals,
                exists,
            } => {
                let body = parsed_body
                    .get_or_insert_with(|| load_json_body(conn, bodies, &candidate.session_id));
                match body {
                    Err(reason) => AssertionReport {
                        id: id.clone(),
                        kind: assertion.kind(),
                        outcome: Outcome::Indeterminate,
                        reason_code: Some(reason),
                        message: format!("The response body could not be evaluated: {reason}."),
                        actual: None,
                        expected: None,
                    },
                    Ok(value) => {
                        match resolve_json_path(value, path, PathCapability::CliJsonPath) {
                            Err(error) => AssertionReport {
                                id: id.clone(),
                                kind: assertion.kind(),
                                outcome: Outcome::Indeterminate,
                                reason_code: Some("JSON_PATH_INVALID"),
                                message: format!("The JSON path was rejected: {error}"),
                                actual: None,
                                expected: None,
                            },
                            Ok(resolution) => json_assertion_report(
                                id,
                                path,
                                equals.as_ref(),
                                *exists,
                                resolution,
                            ),
                        }
                    }
                }
            }
        });
    }
    let failed = assertions
        .iter()
        .any(|assertion| assertion.outcome == Outcome::Failed);
    let indeterminate = assertions
        .iter()
        .any(|assertion| assertion.outcome == Outcome::Indeterminate);
    let outcome = if failed {
        Outcome::Failed
    } else if indeterminate {
        Outcome::Indeterminate
    } else {
        Outcome::Passed
    };
    StepReport {
        id: step.id.clone(),
        request,
        outcome,
        reason_code: (!matches!(outcome, Outcome::Passed)).then_some(if failed {
            "ASSERTIONS_FAILED"
        } else {
            "EVIDENCE_INCOMPLETE"
        }),
        session_id: Some(candidate.session_id),
        assertions,
    }
}

fn step_without_evidence(
    step: &CheckStep,
    request: RequestReport,
    outcome: Outcome,
    reason: &'static str,
    message: String,
) -> StepReport {
    StepReport {
        id: step.id.clone(),
        request,
        outcome,
        reason_code: Some(reason),
        session_id: None,
        assertions: step
            .assertions
            .iter()
            .map(|assertion| AssertionReport {
                id: assertion.id().to_owned(),
                kind: assertion.kind(),
                outcome,
                reason_code: Some(reason),
                message: message.clone(),
                actual: None,
                expected: None,
            })
            .collect(),
    }
}

fn outcome_from_verdict(verdict: Verdict) -> Outcome {
    match verdict {
        Verdict::Passed => Outcome::Passed,
        Verdict::Failed => Outcome::Failed,
        Verdict::Indeterminate => Outcome::Indeterminate,
    }
}

fn reason_code_str(reason: &ReasonCode) -> &'static str {
    match reason {
        ReasonCode::ValueMismatch => "VALUE_MISMATCH",
        ReasonCode::JsonPathMissing => "JSON_PATH_MISSING",
        ReasonCode::JsonPathPresent => "JSON_PATH_PRESENT",
        ReasonCode::JsonPathAmbiguous => "JSON_PATH_AMBIGUOUS",
        ReasonCode::DurationOutOfRange => "DURATION_OUT_OF_RANGE",
        ReasonCode::StrictNumberPrecision => "STRICT_NUMBER_PRECISION",
        ReasonCode::EvidenceUnavailable(_) => "EVIDENCE_INCOMPLETE",
    }
}

fn status_assertion_report(id: &str, equals: u16, actual: u16) -> AssertionReport {
    let assertion = SharedAssertion {
        id: id.to_owned(),
        subject: Subject::Status,
        path: None,
        operator: Operator::Equals,
        expected: ExpectedValue::present(Value::from(equals)),
    };
    let outcome = evaluate_shared_assertion(
        &assertion,
        PathResolution::Single(Value::from(actual)),
        ComparisonPolicy::CliV1,
    )
    .expect("validated status assertion");
    let passed = outcome.verdict == Verdict::Passed;
    AssertionReport {
        id: id.to_owned(),
        kind: "status",
        outcome: outcome_from_verdict(outcome.verdict),
        reason_code: outcome.reason_code.as_ref().map(reason_code_str),
        message: if passed {
            "HTTP status matched.".into()
        } else {
            format!("Expected HTTP status {equals}, obtained {actual}.")
        },
        actual: outcome.actual,
        expected: outcome.expected,
    }
}

fn duration_assertion_report(
    id: &str,
    at_least: Option<u64>,
    at_most: Option<u64>,
    actual: u64,
) -> AssertionReport {
    let assertion = SharedAssertion {
        id: id.to_owned(),
        subject: Subject::DurationMs,
        path: None,
        operator: Operator::DurationRange { at_least, at_most },
        expected: ExpectedValue::Absent,
    };
    let outcome = evaluate_shared_assertion(
        &assertion,
        PathResolution::Single(Value::from(actual)),
        ComparisonPolicy::CliV1,
    )
    .expect("validated duration assertion");
    let passed = outcome.verdict == Verdict::Passed;
    let expected = match (at_least, at_most) {
        (Some(minimum), Some(maximum)) => format!("{minimum}..={maximum} ms"),
        (Some(minimum), None) => format!("at least {minimum} ms"),
        (None, Some(maximum)) => format!("at most {maximum} ms"),
        (None, None) => unreachable!("validated duration bounds"),
    };
    AssertionReport {
        id: id.to_owned(),
        kind: "durationMs",
        outcome: outcome_from_verdict(outcome.verdict),
        reason_code: outcome.reason_code.as_ref().map(reason_code_str),
        message: if passed {
            "Request duration was in range.".into()
        } else {
            format!("Duration {actual} ms was outside {expected}.")
        },
        actual: outcome.actual,
        expected: None,
    }
}

fn shared_json_assertion(
    id: &str,
    path: &str,
    equals: Option<&Value>,
    exists: Option<bool>,
) -> SharedAssertion {
    let (operator, expected) = match (equals, exists) {
        (Some(value), None) => (Operator::Equals, ExpectedValue::present(value.clone())),
        (None, Some(true)) => (Operator::Exists, ExpectedValue::Absent),
        (None, Some(false)) => (Operator::NotExists, ExpectedValue::Absent),
        _ => unreachable!("validated equals or exists"),
    };
    SharedAssertion {
        id: id.to_owned(),
        subject: Subject::ResponseBody,
        path: Some(path.to_owned()),
        operator,
        expected,
    }
}

fn json_assertion_report(
    id: &str,
    path: &str,
    equals: Option<&Value>,
    exists: Option<bool>,
    resolution: PathResolution,
) -> AssertionReport {
    let present = !matches!(resolution, PathResolution::Missing);
    let matches_len = match &resolution {
        PathResolution::Single(_) => 1,
        PathResolution::Multiple { count, .. } => *count,
        PathResolution::Missing | PathResolution::Unavailable(_) => 0,
    };
    let assertion = shared_json_assertion(id, path, equals, exists);
    let outcome = evaluate_shared_assertion(&assertion, resolution, ComparisonPolicy::CliV1)
        .expect("validated jsonPath assertion");
    let reason_code = outcome.reason_code.as_ref().map(reason_code_str);
    let verdict = outcome_from_verdict(outcome.verdict);

    if let Some(exists) = exists {
        let passed = verdict == Outcome::Passed;
        return AssertionReport {
            id: id.to_owned(),
            kind: "jsonPath",
            outcome: verdict,
            reason_code,
            message: if passed {
                if exists {
                    format!("JSON path {path} was present.")
                } else {
                    format!("JSON path {path} was absent.")
                }
            } else if exists {
                format!("JSON path {path} was not found.")
            } else {
                format!("JSON path {path} matched an unexpected value.")
            },
            actual: Some(Value::from(present)),
            expected: None,
        };
    }

    match outcome.reason_code {
        None => AssertionReport {
            id: id.to_owned(),
            kind: "jsonPath",
            outcome: verdict,
            reason_code: None,
            message: format!("JSON path {path} matched."),
            actual: outcome.actual.as_ref().and_then(safe_report_value),
            expected: outcome.expected.as_ref().and_then(safe_report_value),
        },
        Some(ReasonCode::JsonPathMissing) => AssertionReport {
            id: id.to_owned(),
            kind: "jsonPath",
            outcome: verdict,
            reason_code: Some("JSON_PATH_MISSING"),
            message: format!("JSON path {path} was not found."),
            actual: None,
            expected: None,
        },
        Some(ReasonCode::JsonPathAmbiguous) => AssertionReport {
            id: id.to_owned(),
            kind: "jsonPath",
            outcome: verdict,
            reason_code: Some("JSON_PATH_AMBIGUOUS"),
            message: format!("JSON path {path} matched {matches_len} values; use an exact path."),
            actual: None,
            expected: None,
        },
        Some(ReasonCode::ValueMismatch) => {
            let actual = outcome.actual.as_ref().expect("value mismatch actual");
            let expected = outcome.expected.as_ref().expect("value mismatch expected");
            AssertionReport {
                id: id.to_owned(),
                kind: "jsonPath",
                outcome: verdict,
                reason_code: Some("VALUE_MISMATCH"),
                message: format!(
                    "JSON path {path} held a different value (actual type {}, expected type {}).",
                    json_type(actual),
                    json_type(expected)
                ),
                actual: safe_report_value(actual),
                expected: safe_report_value(expected),
            }
        }
        Some(other) => AssertionReport {
            id: id.to_owned(),
            kind: "jsonPath",
            outcome: verdict,
            reason_code,
            message: format!(
                "JSON path {path} could not be evaluated: {}.",
                other.as_str()
            ),
            actual: None,
            expected: None,
        },
    }
}

fn json_type(value: &Value) -> &'static str {
    match value {
        Value::Null => "null",
        Value::Bool(_) => "boolean",
        Value::Number(_) => "number",
        Value::String(_) => "string",
        Value::Array(_) => "array",
        Value::Object(_) => "object",
    }
}

/// Reports are commonly uploaded as CI artifacts. Keep scalar low-risk values,
/// but never copy arbitrary strings or containers from responses.
fn safe_report_value(value: &Value) -> Option<Value> {
    match value {
        Value::Null | Value::Bool(_) | Value::Number(_) => Some(value.clone()),
        Value::String(_) | Value::Array(_) | Value::Object(_) => None,
    }
}

fn load_candidates(
    conn: &Connection,
    run_id: &str,
    request: &RequestSelector,
) -> Result<Vec<Candidate>, aiproxy_db::DbError> {
    let mut statement = conn
        .prepare_cached(
            "SELECT s.id, s.status_code, s.duration_ms
               FROM capture_run_sessions association
               JOIN session_summaries s ON s.id = association.session_id
               JOIN session_completions completion ON completion.session_id = s.id
              WHERE association.run_id = ?1
                AND upper(s.method) = ?2
                AND lower(s.host) = lower(?3)
                AND s.path = ?4
              ORDER BY s.started_at ASC, s.id ASC",
        )
        .map_err(|error| aiproxy_db::DbError::query("prepare run evidence query", error))?;
    let rows = statement
        .query_map(
            aiproxy_db::rusqlite::params![run_id, &request.method, &request.host, &request.path],
            |row| {
                Ok(Candidate {
                    session_id: row.get(0)?,
                    status_code: row.get::<_, i64>(1)?.clamp(0, u16::MAX as i64) as u16,
                    duration_ms: row.get::<_, i64>(2)?.max(0) as u64,
                })
            },
        )
        .map_err(|error| aiproxy_db::DbError::query("query run evidence", error))?;
    rows.collect::<Result<Vec<_>, _>>()
        .map_err(|error| aiproxy_db::DbError::query("collect run evidence", error))
}

fn rule_intervention(
    conn: &Connection,
    session_id: &str,
) -> Result<Option<bool>, aiproxy_db::DbError> {
    // Older runs have no marker. A recorded trace still proves intervention,
    // but an empty trace table cannot establish a clean baseline.
    for table in ["rewrite_runs", "map_runs"] {
        let exists: bool = conn
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='table' AND name=?1)",
                [table],
                |row| row.get(0),
            )
            .map_err(|error| aiproxy_db::DbError::query("inspect rule trace tables", error))?;
        if exists {
            let touched: bool = conn
                .query_row(
                    &format!("SELECT EXISTS(SELECT 1 FROM {table} WHERE session_id=?1)"),
                    [session_id],
                    |row| row.get(0),
                )
                .map_err(|error| aiproxy_db::DbError::query("check rule intervention", error))?;
            if touched {
                return Ok(Some(true));
            }
        }
    }
    capture_runs::rule_intervention_marker(conn, session_id)
}

fn choose_candidate(
    candidates: Vec<Candidate>,
    occurrence: Option<u32>,
) -> Result<Candidate, (Outcome, &'static str, String)> {
    if candidates.is_empty() {
        return Err((
            Outcome::Indeterminate,
            "EVIDENCE_MISSING",
            "No completed session in this run matched the request selector.".into(),
        ));
    }
    if let Some(occurrence) = occurrence {
        return candidates
            .into_iter()
            .nth(occurrence as usize - 1)
            .ok_or_else(|| {
                (
                    Outcome::Indeterminate,
                    "EVIDENCE_MISSING",
                    format!("The run contained fewer than {occurrence} matching sessions."),
                )
            });
    }
    if candidates.len() > 1 {
        return Err((
            Outcome::Indeterminate,
            "REQUEST_AMBIGUOUS",
            format!(
                "{} completed sessions matched; set occurrence to select one.",
                candidates.len()
            ),
        ));
    }
    Ok(candidates.into_iter().next().expect("one candidate"))
}

#[derive(Debug, Deserialize)]
struct StoredBodyReference {
    file_path: Option<String>,
    inline_text: Option<String>,
    base64_text: Option<String>,
    #[serde(default)]
    size_bytes: u64,
    #[serde(default)]
    truncated: bool,
    #[serde(default, alias = "bodyLayerSource")]
    body_layer_source: Option<String>,
}

fn load_json_body(
    conn: &Connection,
    bodies: &BodyStore,
    session_id: &str,
) -> Result<Value, &'static str> {
    let row: Option<(Option<String>, Option<String>)> = conn
        .query_row(
            "SELECT response_body_ref, response_body_state
               FROM session_details WHERE session_summary_id = ?1",
            [session_id],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .optional()
        .map_err(|_| "BODY_QUERY_FAILED")?;
    let Some((reference, state)) = row else {
        return Err("BODY_MISSING");
    };
    if matches!(state.as_deref(), Some("empty" | "dropped")) {
        return Err(if state.as_deref() == Some("dropped") {
            "BODY_DROPPED"
        } else {
            "BODY_MISSING"
        });
    }
    let reference = reference.ok_or("BODY_MISSING")?;
    let reference: StoredBodyReference =
        serde_json::from_str(&reference).map_err(|_| "BODY_REFERENCE_INVALID")?;
    if reference.truncated {
        return Err("BODY_TRUNCATED");
    }
    if reference.size_bytes > MAX_JSON_BODY_BYTES {
        return Err("BODY_TOO_LARGE");
    }
    let layer = reference.body_layer_source.as_deref();
    if layer == Some("undecoded") {
        return Err("BODY_NOT_DECODED");
    }
    if layer.is_some_and(|value| !matches!(value, "decoded" | "identity" | "unknown")) {
        return Err("BODY_NOT_DECODED");
    }
    let bytes = if let Some(file_path) = reference.file_path.as_deref() {
        let reader = bodies
            .open_body_reader(file_path)
            .map_err(|_| "BODY_UNAVAILABLE")?;
        let mut bytes = Vec::new();
        reader
            .take(MAX_JSON_BODY_BYTES + 1)
            .read_to_end(&mut bytes)
            .map_err(|_| "BODY_UNAVAILABLE")?;
        if bytes.len() as u64 > MAX_JSON_BODY_BYTES {
            return Err("BODY_TOO_LARGE");
        }
        bytes
    } else if let Some(encoded) = reference.base64_text.as_deref() {
        base64::engine::general_purpose::STANDARD
            .decode(encoded)
            .map_err(|_| "BODY_REFERENCE_INVALID")?
    } else if let Some(text) = reference.inline_text.as_deref() {
        text.as_bytes().to_vec()
    } else {
        return Err("BODY_MISSING");
    };
    if bytes.len() as u64 > MAX_JSON_BODY_BYTES {
        return Err("BODY_TOO_LARGE");
    }
    serde_json::from_slice(&bytes).map_err(|_| "BODY_NOT_JSON")
}

fn summarize(cases: &[CaseReport]) -> Summary {
    let mut summary = Summary {
        cases: cases.len(),
        ..Summary::default()
    };
    for case in cases {
        match case.outcome {
            Outcome::Passed => summary.passed_cases += 1,
            Outcome::Failed => summary.failed_cases += 1,
            Outcome::Indeterminate => summary.indeterminate_cases += 1,
            Outcome::Error => summary.failed_cases += 1,
        }
        for assertion in case.steps.iter().flat_map(|step| &step.assertions) {
            summary.assertions += 1;
            match assertion.outcome {
                Outcome::Passed => summary.passed_assertions += 1,
                Outcome::Failed => summary.failed_assertions += 1,
                Outcome::Indeterminate => summary.indeterminate_assertions += 1,
                Outcome::Error => summary.failed_assertions += 1,
            }
        }
    }
    summary
}

fn xml_escape(value: &str) -> String {
    value
        .replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&apos;")
}

fn junit_xml(report: &VerificationReport) -> String {
    if report.outcome == Outcome::Error {
        let reason = report.reason_code.as_deref().unwrap_or("VERIFY_ERROR");
        return format!(
            "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<testsuites name=\"aiproxy-headless\" tests=\"1\" failures=\"0\" errors=\"1\"><testsuite name=\"{}\" tests=\"1\" failures=\"0\" errors=\"1\"><testcase classname=\"run\" name=\"verify\"><error type=\"{}\" message=\"{}\" /></testcase></testsuite></testsuites>\n",
            xml_escape(&report.run_id),
            xml_escape(reason),
            xml_escape(reason),
        );
    }
    let mut suites = Vec::new();
    let mut total_tests = 0usize;
    let mut total_failures = 0usize;
    let mut total_errors = 0usize;
    for case in &report.cases {
        let mut testcases = Vec::new();
        let mut failures = 0usize;
        let mut errors = 0usize;
        for step in &case.steps {
            for assertion in &step.assertions {
                let name = format!("{} / {} / {}", case.id, step.id, assertion.id);
                let classname = format!("{}:{}:{}", case.id, step.id, assertion.kind);
                let body = match assertion.outcome {
                    Outcome::Passed => String::new(),
                    Outcome::Failed => {
                        failures += 1;
                        format!(
                            "<failure type=\"{}\" message=\"{}\" />",
                            xml_escape(assertion.reason_code.unwrap_or("ASSERTION_FAILED")),
                            xml_escape(&assertion.message)
                        )
                    }
                    Outcome::Indeterminate | Outcome::Error => {
                        errors += 1;
                        format!(
                            "<error type=\"{}\" message=\"{}\" />",
                            xml_escape(assertion.reason_code.unwrap_or("EVIDENCE_INCOMPLETE")),
                            xml_escape(&assertion.message)
                        )
                    }
                };
                testcases.push(format!(
                    "<testcase classname=\"{}\" name=\"{}\">{}</testcase>",
                    xml_escape(&classname),
                    xml_escape(&name),
                    body
                ));
            }
        }
        if testcases.is_empty() {
            failures = 1;
            testcases.push(format!(
                "<testcase classname=\"{}\" name=\"{}\"><failure type=\"{}\" message=\"{}\" /></testcase>",
                xml_escape(&case.id),
                xml_escape(&case.id),
                xml_escape(case.reason_code.unwrap_or("NO_CONFIRMED_ASSERTIONS")),
                xml_escape("The case contains no evaluable assertions."),
            ));
        }
        let tests = testcases.len();
        total_tests += tests;
        total_failures += failures;
        total_errors += errors;
        suites.push(format!(
            "<testsuite name=\"{}\" tests=\"{}\" failures=\"{}\" errors=\"{}\">{}</testsuite>",
            xml_escape(&case.id),
            tests,
            failures,
            errors,
            testcases.join("")
        ));
    }
    format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<testsuites name=\"aiproxy-headless\" tests=\"{}\" failures=\"{}\" errors=\"{}\">{}</testsuites>\n",
        total_tests,
        total_failures,
        total_errors,
        suites.join("")
    )
}

fn write_reports(
    report_dir: &Path,
    report: &VerificationReport,
) -> Result<(PathBuf, PathBuf), String> {
    fs::create_dir_all(report_dir).map_err(|error| format!("create report directory: {error}"))?;
    let json_path = report_dir.join("report.json");
    let junit_path = report_dir.join("report.junit.xml");
    let json = serde_json::to_string_pretty(report).map_err(|error| error.to_string())?;
    fs::write(&json_path, format!("{json}\n"))
        .map_err(|error| format!("write JSON report: {error}"))?;
    fs::write(&junit_path, junit_xml(report))
        .map_err(|error| format!("write JUnit report: {error}"))?;
    let json_path = fs::canonicalize(&json_path).unwrap_or(json_path);
    let junit_path = fs::canonicalize(&junit_path).unwrap_or(junit_path);
    Ok((
        dunce::simplified(&json_path).to_path_buf(),
        dunce::simplified(&junit_path).to_path_buf(),
    ))
}

/// Run the read-only verification command and return its stable process exit
/// code. A report is written for every judgment, including an unavailable run.
pub fn run(paths: &AppPaths, run_id: &str, check_path: &Path, report_dir: &Path) -> i32 {
    let check = match load_check(check_path) {
        Ok(check) => Some(check),
        Err(error) => {
            eprintln!("aiproxy-capture: invalid check file: {error}");
            let report = empty_report(run_id, Outcome::Error, Some("INVALID_CHECK_FILE"));
            if let Err(write_error) = write_reports(report_dir, &report) {
                eprintln!("aiproxy-capture: {write_error}");
            }
            return 2;
        }
    };
    let conn = match open_read_only_database(&paths.db_path) {
        Ok(conn) => conn,
        Err(error) => {
            eprintln!("aiproxy-capture: open database read-only: {error}");
            let report = empty_report(run_id, Outcome::Error, Some("DATABASE_UNAVAILABLE"));
            let _ = write_reports(report_dir, &report);
            return 3;
        }
    };
    let run = match capture_runs::get_run(&conn, run_id) {
        Ok(Some(run)) => run,
        Ok(None) => {
            let report = empty_report(run_id, Outcome::Error, Some("RUN_NOT_FOUND"));
            return publish(report, report_dir);
        }
        Err(error) => {
            eprintln!("aiproxy-capture: read capture run: {error}");
            let report = empty_report(run_id, Outcome::Error, Some("RUN_QUERY_FAILED"));
            return publish(report, report_dir);
        }
    };
    if run.status != RUN_STATUS_COMPLETED {
        let report = empty_report(run_id, Outcome::Error, Some("RUN_NOT_COMPLETED"));
        return publish(report, report_dir);
    }
    let report = verification_report(&conn, paths, &run, check.expect("check parsed"));
    publish(report, report_dir)
}

fn publish(report: VerificationReport, report_dir: &Path) -> i32 {
    let outcome = report.outcome;
    let report_paths = write_reports(report_dir, &report);
    match report_paths {
        Ok((json_path, junit_path)) => {
            let summary = serde_json::json!({
                "outcome": outcome,
                "runId": report.run_id,
                "reasonCode": report.reason_code,
                "summary": report.summary,
                "reportJson": json_path,
                "reportJunit": junit_path,
            });
            if let Err(error) = crate::print_json(summary) {
                eprintln!("aiproxy-capture: print verification summary: {error}");
                return 3;
            }
            outcome.exit_code()
        }
        Err(error) => {
            eprintln!("aiproxy-capture: {error}");
            3
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::capture::persist_session;
    use aiproxy_db::rules;
    use aiproxy_proxy_core::{
        BodyLayerSource, CaptureSessionMetadata, MapTrace, ProxyBodyReference, ProxySessionDetail,
        ProxySessionSummary, RewriteTrace, RewriteTraceEntry,
    };
    use serde_json::json;

    fn assertion(id: &str, kind: &str) -> Assertion {
        serde_json::from_value(serde_json::json!({
            "id": id,
            "type": kind,
            "equals": 200
        }))
        .unwrap()
    }

    #[test]
    fn validation_rejects_empty_or_ambiguous_json_assertions() {
        let invalid: Assertion = serde_json::from_value(serde_json::json!({
            "id": "offer",
            "type": "jsonPath",
            "path": "$.offer"
        }))
        .unwrap();
        assert!(validate_assertion(&invalid).is_err());
        let ambiguous: Assertion = serde_json::from_value(serde_json::json!({
            "id": "offer",
            "type": "jsonPath",
            "path": "$.offer",
            "exists": true,
            "equals": true
        }))
        .unwrap();
        assert!(validate_assertion(&ambiguous).is_err());
        let null_expected: Assertion = serde_json::from_value(serde_json::json!({
        "id": "offer",
        "type": "jsonPath",
        "path": "$.offer",
        "equals": null
        }))
        .unwrap();
        assert!(validate_assertion(&null_expected).is_ok());

        let wildcard: Assertion = serde_json::from_value(serde_json::json!({
            "id": "items",
            "type": "jsonPath",
            "path": "$.items[*].id",
            "exists": true
        }))
        .unwrap();
        assert!(validate_assertion(&wildcard).is_ok());
        let missing_dollar: Assertion = serde_json::from_value(serde_json::json!({
            "id": "items",
            "type": "jsonPath",
            "path": "items[0]",
            "exists": true
        }))
        .unwrap();
        assert!(validate_assertion(&missing_dollar).is_err());
    }

    #[test]
    fn json_assertions_keep_cli_v1_strict_types_nulls_and_wildcard_cardinality() {
        let seven = json!(7);
        let seven_string = json!("7");
        let report = json_assertion_report(
            "count",
            "$.count",
            Some(&seven_string),
            None,
            PathResolution::Single(seven.clone()),
        );
        assert_eq!(report.outcome, Outcome::Failed);
        assert_eq!(report.reason_code, Some("VALUE_MISMATCH"));
        assert_eq!(report.actual, Some(seven.clone()));
        assert_eq!(
            report.expected, None,
            "string expectations are not reported"
        );

        let hundred = json!(100);
        let hundred_string = json!("100");
        let report = json_assertion_report(
            "count",
            "$.count",
            Some(&hundred),
            None,
            PathResolution::Single(hundred_string.clone()),
        );
        assert_eq!(report.outcome, Outcome::Failed);
        assert_eq!(report.reason_code, Some("VALUE_MISMATCH"));
        assert_eq!(report.actual, None, "string actual values are not reported");
        assert_eq!(report.expected, Some(hundred.clone()));

        let report = json_assertion_report(
            "count",
            "$.count",
            Some(&hundred),
            None,
            PathResolution::Single(json!("0100")),
        );
        assert_eq!(report.outcome, Outcome::Failed);

        let report = json_assertion_report(
            "count",
            "$.count",
            Some(&json!("100")),
            None,
            PathResolution::Single(json!("100")),
        );
        assert_eq!(report.outcome, Outcome::Passed);
        assert_eq!(report.actual, None);
        assert_eq!(report.expected, None);

        let report = json_assertion_report(
            "count",
            "$.count",
            Some(&json!(100.0)),
            None,
            PathResolution::Single(hundred),
        );
        assert_eq!(report.outcome, Outcome::Failed);
        assert_eq!(report.reason_code, Some("VALUE_MISMATCH"));

        let null = Value::Null;
        let report = json_assertion_report(
            "offer",
            "$.offer",
            Some(&null),
            None,
            PathResolution::Single(null.clone()),
        );
        assert_eq!(report.outcome, Outcome::Passed);
        assert_eq!(report.actual, Some(Value::Null));
        assert_eq!(report.expected, Some(Value::Null));

        let report = json_assertion_report(
            "offer",
            "$.offer",
            Some(&null),
            None,
            PathResolution::Missing,
        );
        assert_eq!(report.outcome, Outcome::Failed);
        assert_eq!(report.reason_code, Some("JSON_PATH_MISSING"));
        assert_eq!(report.actual, None);
        assert_eq!(report.expected, None);
    }

    #[test]
    fn json_assertions_use_shared_wildcard_cardinality_and_report_safe_values() {
        let root = json!({"items": [{"id": 1}, {"id": 2}], "single": [{"id": 7}]});
        let multiple =
            resolve_json_path(&root, "$.items[*].id", PathCapability::CliJsonPath).unwrap();
        let one = json!(1);
        let report =
            json_assertion_report("items", "$.items[*].id", Some(&one), None, multiple.clone());
        assert_eq!(report.outcome, Outcome::Indeterminate);
        assert_eq!(report.reason_code, Some("JSON_PATH_AMBIGUOUS"));
        assert!(report.message.contains("matched 2 values"));
        assert_eq!(report.actual, None);
        assert_eq!(report.expected, None);

        let report =
            json_assertion_report("items", "$.items[*].id", None, Some(true), multiple.clone());
        assert_eq!(report.outcome, Outcome::Passed);
        assert_eq!(report.reason_code, None);
        assert_eq!(report.actual, Some(Value::Bool(true)));
        assert_eq!(report.expected, None);

        let report = json_assertion_report("items", "$.items[*].id", None, Some(false), multiple);
        assert_eq!(report.outcome, Outcome::Failed);
        assert_eq!(report.reason_code, Some("JSON_PATH_PRESENT"));
        assert_eq!(report.actual, Some(Value::Bool(true)));

        let single =
            resolve_json_path(&root, "$.single[*].id", PathCapability::CliJsonPath).unwrap();
        let seven = json!(7);
        let report = json_assertion_report("single", "$.single[*].id", Some(&seven), None, single);
        assert_eq!(report.outcome, Outcome::Passed);
        assert_eq!(report.actual, Some(seven.clone()));
        assert_eq!(report.expected, Some(seven));

        let missing =
            resolve_json_path(&root, "$.missing[*].id", PathCapability::CliJsonPath).unwrap();
        let report = json_assertion_report("missing", "$.missing[*].id", None, Some(true), missing);
        assert_eq!(report.outcome, Outcome::Failed);
        assert_eq!(report.reason_code, Some("JSON_PATH_MISSING"));
    }

    #[test]
    fn draft_and_empty_cases_never_pass() {
        let check = CheckFile {
            schema_version: 1,
            cases: vec![
                CheckCase {
                    id: "draft".into(),
                    name: None,
                    status: CaseStatus::Draft,
                    steps: vec![],
                },
                CheckCase {
                    id: "empty".into(),
                    name: None,
                    status: CaseStatus::Confirmed,
                    steps: vec![],
                },
            ],
        };
        validate_check(&check).unwrap();
        assert_eq!(assertion("status", "status").kind(), "status");
    }

    #[test]
    fn reports_never_include_arbitrary_strings_or_objects() {
        assert_eq!(safe_report_value(&serde_json::json!("secret")), None);
        assert_eq!(
            safe_report_value(&serde_json::json!({"token": "secret"})),
            None
        );
        assert_eq!(
            safe_report_value(&serde_json::json!(true)),
            Some(serde_json::json!(true))
        );
    }

    #[test]
    fn junit_escapes_values_and_treats_indeterminate_as_error() {
        let report = VerificationReport {
            schema_version: 1,
            generated_at: "2026-12-24T00:00:00Z".into(),
            run_id: "run".into(),
            outcome: Outcome::Indeterminate,
            reason_code: Some("EVIDENCE_INCOMPLETE".into()),
            cases: vec![CaseReport {
                id: "case<&".into(),
                name: None,
                status: "confirmed".into(),
                outcome: Outcome::Indeterminate,
                reason_code: Some("EVIDENCE_INCOMPLETE"),
                steps: vec![StepReport {
                    id: "step".into(),
                    request: RequestReport {
                        method: "GET".into(),
                        host: "example.test".into(),
                        path: "/".into(),
                        occurrence: None,
                    },
                    outcome: Outcome::Indeterminate,
                    reason_code: Some("EVIDENCE_INCOMPLETE"),
                    session_id: None,
                    assertions: vec![AssertionReport {
                        id: "a".into(),
                        kind: "status",
                        outcome: Outcome::Indeterminate,
                        reason_code: Some("EVIDENCE_MISSING"),
                        message: "missing <value>".into(),
                        actual: None,
                        expected: None,
                    }],
                }],
            }],
            summary: Summary::default(),
        };
        let xml = junit_xml(&report);
        assert!(xml.contains("case&lt;&amp;"));
        assert!(xml.contains("errors=\"1\""));
        assert!(xml.contains("<error"));
        assert!(!xml.contains("missing <value>"));
    }

    #[test]
    fn duplicate_assertion_ids_are_rejected() {
        let check = CheckFile {
            schema_version: 1,
            cases: vec![CheckCase {
                id: "case".into(),
                name: None,
                status: CaseStatus::Confirmed,
                steps: vec![CheckStep {
                    id: "step".into(),
                    request: RequestSelector {
                        method: "GET".into(),
                        host: "example.test".into(),
                        path: "/".into(),
                        occurrence: None,
                    },
                    assertions: vec![assertion("same", "status"), assertion("same", "status")],
                }],
            }],
        };
        assert!(validate_check(&check).is_err());
    }

    fn running_fixture() -> (tempfile::TempDir, Connection, AppPaths) {
        let dir = tempfile::tempdir().unwrap();
        let conn = aiproxy_db::connection::open_database_in(dir.path()).unwrap();
        capture_runs::start_run(&conn, "run-1", "2026-12-24T00:00:00Z").unwrap();
        capture_runs::mark_running(
            &conn,
            "run-1",
            "http://127.0.0.1:8888",
            "2026-12-24T00:00:01Z",
        )
        .unwrap();
        let paths = AppPaths {
            data_dir: dir.path().to_path_buf(),
            db_path: dir.path().join("aiproxy.db"),
            body_dir: dir.path().join("bodies"),
            config_path: dir.path().join("agent-access.json"),
            audit_path: dir.path().join("agent-audit.jsonl"),
        };
        (dir, conn, paths)
    }

    fn orders_session() -> ProxySessionDetail {
        let body = r#"{"offer":true,"token":"s3cr3t"}"#;
        let id = "session-1";
        ProxySessionDetail {
            summary: ProxySessionSummary {
                id: id.into(),
                method: "GET".into(),
                host: "api.example.test".into(),
                path: "/orders".into(),
                protocol: "http".into(),
                scheme: "https".into(),
                http_version: "HTTP/1.1".into(),
                transport_protocol: "tcp".into(),
                application_protocol: "http".into(),
                started_at: "2026-12-24T00:00:02Z".into(),
                finished_at: "2026-12-24T00:00:02Z".into(),
                duration_ms: 120,
                size_bytes: body.len(),
                status_code: 200,
                url: "https://api.example.test/orders".into(),
                response_mime_type: Some("application/json".into()),
                failure: None,
            },
            id: id.into(),
            query_params: vec![],
            cookies: vec![],
            request_headers: vec![],
            response_headers: vec![],
            raw_request_head: None,
            raw_response_head: None,
            client_address: None,
            server_ip: None,
            tls_cipher_suite: None,
            tls_protocol: None,
            request_body: None,
            response_body: Some(ProxyBodyReference::from_decoded_bytes(
                body.as_bytes().to_vec(),
                Some("application/json".into()),
                body.len(),
                false,
                true,
                Some(BodyLayerSource::Identity),
            )),
            request_body_state: None,
            response_body_state: None,
            timing: None,
            timing_source: None,
            trailers: None,
            h2_stream_id: None,
            via_upstream_proxy: None,
            failure: None,
            rewrite_traces: vec![],
            map_traces: vec![],
            script_traces: vec![],
            throttle_traces: vec![],
        }
    }

    fn captured_fixture(
        sessions: impl IntoIterator<Item = (CaptureSessionMetadata, ProxySessionDetail)>,
    ) -> (tempfile::TempDir, Connection, AppPaths, CaptureRunRow) {
        let (dir, conn, paths) = running_fixture();
        let bodies = BodyStore::new(paths.body_dir.clone());
        for session in sessions {
            persist_session(&conn, &bodies, session, "run-1").unwrap();
        }
        capture_runs::mark_stopping(&conn, "run-1").unwrap();
        capture_runs::finish_run(
            &conn,
            "run-1",
            RUN_STATUS_COMPLETED,
            Some("shutdown_requested"),
            "2026-12-24T00:00:03Z",
        )
        .unwrap();
        let run = capture_runs::get_run(&conn, "run-1").unwrap().unwrap();
        (dir, conn, paths, run)
    }

    fn completed_fixture() -> (tempfile::TempDir, Connection, AppPaths, CaptureRunRow) {
        captured_fixture([(CaptureSessionMetadata::default(), orders_session())])
    }

    fn body_rewrite() -> RewriteTrace {
        RewriteTrace {
            duration_ms: 1,
            entries: vec![RewriteTraceEntry {
                after: Some("true".into()),
                before: Some("false".into()),
                kind: "body".into(),
                key: Some("offer".into()),
                message: None,
                sequence: 0,
            }],
            outcome: "success".into(),
            rule_id: "rewrite-1".into(),
            rule_name: "Replace order response".into(),
            rewrite_type: "body".into(),
            stage: "response".into(),
        }
    }

    fn map_local() -> MapTrace {
        MapTrace {
            duration_ms: 1,
            failure_reason: None,
            local_path: Some("orders.json".into()),
            mapped_url: None,
            mode: "local".into(),
            original_url: "https://api.example.test/orders".into(),
            outcome: "success".into(),
            rule_id: "map-1".into(),
            rule_name: "Local orders".into(),
            source_pattern: "https://api.example.test/orders".into(),
            target_value: "orders.json".into(),
        }
    }

    fn verify_status(paths: &AppPaths) -> (i32, Value) {
        let check = serde_json::json!({
            "schemaVersion": 1,
            "cases": [{
                "id": "orders",
                "status": "confirmed",
                "steps": [{
                    "id": "fetch",
                    "request": {"method": "GET", "host": "api.example.test", "path": "/orders"},
                    "assertions": [{"id": "status", "type": "status", "equals": 200}]
                }]
            }]
        });
        let file = paths.data_dir.join("check.json");
        let reports = paths.data_dir.join("reports");
        fs::write(&file, check.to_string()).unwrap();
        let code = run(paths, "run-1", &file, &reports);
        let json = fs::read(reports.join("report.json")).unwrap();
        (code, serde_json::from_slice(&json).unwrap())
    }

    fn assert_indeterminate(paths: &AppPaths, reason: &str) {
        let (code, report) = verify_status(paths);
        assert_eq!(code, 1);
        assert_eq!(report["outcome"], "indeterminate");
        let assertion = &report["cases"][0]["steps"][0]["assertions"][0];
        assert_eq!(assertion["reasonCode"], reason);
    }

    #[test]
    fn clean_terminal_is_eligible_for_status_verification() {
        let (_dir, _conn, paths, _) = completed_fixture();

        let (code, report) = verify_status(&paths);

        assert_eq!(code, 0);
        assert_eq!(report["outcome"], "passed");
    }

    #[test]
    fn rewritten_response_cannot_pass_a_matching_status_check() {
        let mut session = orders_session();
        session.rewrite_traces.push(body_rewrite());

        let (_dir, conn, paths, _) = captured_fixture([(Default::default(), session)]);

        assert_indeterminate(&paths, "RULE_INTERVENTION");
        let runs = rules::load_rewrite_runs_for_session(&conn, "session-1").unwrap();
        assert_eq!(runs[0].rule_id, "rewrite-1");
        let entries =
            rules::load_rewrite_run_entries(&conn, std::slice::from_ref(&runs[0].id)).unwrap();
        assert_eq!(entries[0].after_value.as_deref(), Some("true"));
    }

    #[test]
    fn map_local_cannot_pass_a_matching_status_check() {
        let mut session = orders_session();
        session.map_traces.push(map_local());

        let (_dir, conn, paths, _) = captured_fixture([(Default::default(), session)]);

        assert_indeterminate(&paths, "RULE_INTERVENTION");
        let maps = rules::load_map_runs_for_session(&conn, "session-1").unwrap();
        assert_eq!(maps[0].rule_id, "map-1");
    }

    #[test]
    fn pending_map_evidence_survives_a_terminal_without_traces() {
        let mut pending = orders_session();
        pending.summary.status_code = 0;
        pending.response_body = None;
        pending.map_traces.push(map_local());

        let (_dir, conn, paths, _) = captured_fixture([
            (Default::default(), pending),
            (Default::default(), orders_session()),
        ]);

        assert_indeterminate(&paths, "RULE_INTERVENTION");
        let marker = capture_runs::rule_intervention_marker(&conn, "session-1").unwrap();
        assert_eq!(marker, Some(true));
        let maps = rules::load_map_runs_for_session(&conn, "session-1").unwrap();
        assert_eq!(maps.len(), 1);
    }

    #[test]
    fn budget_degradation_cannot_hide_a_rule_intervention() {
        let metadata = CaptureSessionMetadata {
            rule_intervention: true,
            ..Default::default()
        };

        let (_dir, _conn, paths, _) = captured_fixture([(metadata, orders_session())]);

        assert_indeterminate(&paths, "RULE_INTERVENTION");
    }

    #[test]
    fn legacy_run_without_rule_evidence_stays_indeterminate_after_migration() {
        let (_dir, conn, paths, _) = completed_fixture();
        conn.execute_batch("ALTER TABLE capture_run_sessions DROP COLUMN rule_intervention;")
            .unwrap();
        assert_indeterminate(&paths, "RULE_EVIDENCE_UNAVAILABLE");

        // Simulate an unversioned legacy database so the writable migration
        // path restores the dropped baseline column.
        conn.pragma_update(None, "user_version", 0).unwrap();
        aiproxy_db::schema::run_migrations(&conn).unwrap();
        let restored: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM pragma_table_info('capture_run_sessions') \
                 WHERE name = 'rule_intervention'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(
            restored, 1,
            "baseline migration must restore rule_intervention"
        );
        assert_eq!(
            aiproxy_db::connection::inspect_schema_version(&conn)
                .unwrap()
                .database_version,
            aiproxy_db::schema::CURRENT_SCHEMA_VERSION
        );

        assert_indeterminate(&paths, "RULE_EVIDENCE_UNAVAILABLE");
    }

    #[test]
    fn trace_write_failure_rolls_back_session_completion_and_run_association() {
        let (_dir, conn, paths) = running_fixture();
        let bodies = BodyStore::new(paths.body_dir);
        let mut terminal = orders_session();
        terminal.rewrite_traces.push(body_rewrite());
        terminal.map_traces.push(map_local());
        conn.execute_batch(
            "CREATE TRIGGER reject_map BEFORE INSERT ON map_runs
             BEGIN SELECT RAISE(ABORT, 'test map write failure'); END;",
        )
        .unwrap();

        let error =
            persist_session(&conn, &bodies, (Default::default(), terminal), "run-1").unwrap_err();

        assert!(error.to_string().contains("test map write failure"));
        assert_eq!(capture_runs::count_sessions(&conn, "run-1").unwrap(), 0);
        let completed = aiproxy_db::session_completion::is_session_completed(&conn, "session-1");
        assert!(!completed.unwrap());
        let summary = aiproxy_db::sessions::load_session_summary(&conn, "session-1").unwrap();
        assert!(summary.is_none());
        let runs = rules::load_rewrite_runs_for_session(&conn, "session-1").unwrap();
        assert!(runs.is_empty());
    }

    fn parsed_check(value: Value) -> CheckFile {
        let check: CheckFile = serde_json::from_value(value).unwrap();
        validate_check(&check).unwrap();
        check
    }

    #[test]
    fn completed_run_evidence_passes_and_never_leaks_strings() {
        let (_dir, conn, paths, run) = completed_fixture();
        let check = parsed_check(serde_json::json!({
            "schemaVersion": 1,
            "cases": [{
                "id": "orders",
                "status": "confirmed",
                "steps": [{
                    "id": "fetch",
                    "request": {"method": "GET", "host": "API.example.test", "path": "/orders"},
                    "assertions": [
                        {"id": "status", "type": "status", "equals": 200},
                        {"id": "duration", "type": "durationMs", "atMost": 150},
                        {"id": "offer", "type": "jsonPath", "path": "$.offer", "equals": true}
                    ]
                }]
            }]
        }));
        let report = verification_report(&conn, &paths, &run, check);
        assert_eq!(report.outcome, Outcome::Passed);
        assert_eq!(report.summary.passed_assertions, 3);

        let check = parsed_check(serde_json::json!({
            "schemaVersion": 1,
            "cases": [{
                "id": "orders",
                "status": "confirmed",
                "steps": [{
                    "id": "fetch",
                    "request": {"method": "GET", "host": "api.example.test", "path": "/orders"},
                    "assertions": [
                        {"id": "token", "type": "jsonPath", "path": "$.token", "equals": "not-the-token"}
                    ]
                }]
            }]
        }));
        let report = verification_report(&conn, &paths, &run, check);
        assert_eq!(report.outcome, Outcome::Failed);
        let serialized = serde_json::to_string(&report).unwrap();
        assert!(!serialized.contains("s3cr3t"));
        assert!(!serialized.contains("not-the-token"));
        assert!(serialized.contains("VALUE_MISMATCH"));
    }

    #[test]
    fn missing_or_ambiguous_evidence_is_not_a_pass() {
        let (_dir, conn, paths, run) = completed_fixture();
        let check = parsed_check(serde_json::json!({
            "schemaVersion": 1,
            "cases": [{
                "id": "orders",
                "status": "confirmed",
                "steps": [{
                    "id": "missing",
                    "request": {"method": "POST", "host": "api.example.test", "path": "/orders"},
                    "assertions": [{"id": "status", "type": "status", "equals": 200}]
                }]
            }]
        }));
        let report = verification_report(&conn, &paths, &run, check);
        assert_eq!(report.outcome, Outcome::Indeterminate);
        assert_eq!(
            report.cases[0].steps[0].assertions[0].reason_code,
            Some("EVIDENCE_MISSING")
        );
    }

    #[test]
    fn draft_cases_do_not_count_as_confirmed_assertions() {
        let (_dir, conn, paths, run) = completed_fixture();
        let check = parsed_check(serde_json::json!({
            "schemaVersion": 1,
            "cases": [{
                "id": "draft",
                "status": "draft",
                "steps": [{
                    "id": "fetch",
                    "request": {"method": "GET", "host": "api.example.test", "path": "/orders"},
                    "assertions": [{"id": "status", "type": "status", "equals": 200}]
                }]
            }]
        }));
        let report = verification_report(&conn, &paths, &run, check);
        assert_eq!(report.outcome, Outcome::Failed);
        assert_eq!(
            report.reason_code.as_deref(),
            Some("NO_CONFIRMED_ASSERTIONS")
        );
    }
}
