use std::collections::HashMap;

use aiproxy_proxy_core::{
    BodyCaptureState, BodyLayerSource, MapTrace, OfflineEvaluationResult, OfflineHeader,
    ProxyHeaderEntry, ProxySessionDetail, RewriteTrace,
};
use aiproxy_verification::{
    evaluate_assertion as evaluate_shared_assertion, resolve_json_path,
    Assertion as SharedAssertion, ComparisonPolicy, EvaluationOutcome, ExpectedValue, Operator,
    PathCapability, PathResolution, Subject, Verdict,
};
use base64::{engine::general_purpose::STANDARD, Engine as _};
use serde_json::{json, Value};

use super::{AutomationAssertion, AutomationAssertionResult};

type Headers = HashMap<String, Value>;
type BodyResult = Result<String, &'static str>;

fn captured_headers(headers: &[ProxyHeaderEntry]) -> Headers {
    headers
        .iter()
        .map(|h| (h.name.to_ascii_lowercase(), json!(h.value)))
        .collect()
}

fn offline_headers(headers: &[OfflineHeader]) -> Headers {
    headers
        .iter()
        .map(|h| (h.name.to_ascii_lowercase(), json!(h.value)))
        .collect()
}

fn incomplete_body(detail: &ProxySessionDetail) -> bool {
    detail.response_body_state == Some(BodyCaptureState::Dropped)
        || (detail.response_body_state == Some(BodyCaptureState::Present)
            && detail.response_body.is_none())
        || detail.response_body.as_ref().is_some_and(|body| {
            body.truncated || body.body_layer_source == Some(BodyLayerSource::Undecoded)
        })
}

pub(super) fn captured_body(detail: &ProxySessionDetail) -> BodyResult {
    if incomplete_body(detail) {
        return Err("Captured response body is incomplete or undecoded.");
    }
    let Some(body) = &detail.response_body else {
        return match detail.response_body_state {
            Some(BodyCaptureState::Empty) => Ok(String::new()),
            _ => Err("Captured response body is unavailable."),
        };
    };
    let bytes = body
        .read_bytes()
        .map_err(|_| "Captured response body could not be read.")?;
    String::from_utf8(bytes).map_err(|_| "Captured response body is not UTF-8.")
}

pub(super) fn offline_body(
    result: &OfflineEvaluationResult,
    baseline: Option<&ProxySessionDetail>,
) -> BodyResult {
    let local = result
        .map_traces
        .iter()
        .any(|t| t.mode == "local" && t.outcome == "success");
    if result.response_status.is_none() || (!local && baseline.is_some_and(incomplete_body)) {
        return Err("Offline response body is unavailable or incomplete.");
    }
    let bytes = STANDARD
        .decode(&result.response_body_base64)
        .map_err(|_| "Invalid offline response encoding.")?;
    String::from_utf8(bytes).map_err(|_| "Offline response body is not UTF-8.")
}

pub(super) struct VerificationObservations<'a> {
    status: Option<Value>,
    duration: Value,
    url: &'a str,
    request: Option<Headers>,
    response: Option<Headers>,
    rewrite: &'a [RewriteTrace],
    map: &'a [MapTrace],
    matched: &'a [String],
}

impl<'a> VerificationObservations<'a> {
    pub(super) fn offline(result: &'a OfflineEvaluationResult, matched: &'a [String]) -> Self {
        Self {
            status: result.response_status.map(Value::from),
            duration: json!(0),
            url: &result.final_url,
            request: Some(offline_headers(&result.request_headers)),
            response: result
                .response_status
                .map(|_| offline_headers(&result.response_headers)),
            rewrite: &result.rewrite_traces,
            map: &result.map_traces,
            matched,
        }
    }

    pub(super) fn session(detail: &'a ProxySessionDetail, matched: &'a [String]) -> Self {
        Self {
            status: Some(json!(detail.summary.status_code)),
            duration: json!(detail.summary.duration_ms as u64),
            url: &detail.summary.url,
            request: Some(captured_headers(&detail.request_headers)),
            response: Some(captured_headers(&detail.response_headers)),
            rewrite: &detail.rewrite_traces,
            map: &detail.map_traces,
            matched,
        }
    }

    pub(super) fn proxy(
        status: u16,
        url: &'a str,
        response: &[OfflineHeader],
        duration_ms: u64,
        detail: Option<&'a ProxySessionDetail>,
        matched: &'a [String],
    ) -> Self {
        Self {
            status: Some(json!(status)),
            duration: json!(duration_ms),
            url,
            request: detail.map(|d| captured_headers(&d.request_headers)),
            response: Some(offline_headers(response)),
            rewrite: detail.map_or(&[], |d| d.rewrite_traces.as_slice()),
            map: detail.map_or(&[], |d| d.map_traces.as_slice()),
            matched,
        }
    }

    pub(super) fn evaluate(
        &self,
        assertions: &[AutomationAssertion],
        status: &mut String,
        read_body: impl FnOnce() -> BodyResult,
    ) -> Vec<AutomationAssertionResult> {
        let needs = |subject| assertions.iter().any(|a| a.subject == subject);
        let query = url::Url::parse(self.url).map(|url| {
            url.query_pairs()
                .map(|(k, v)| (k.into_owned(), json!(v)))
                .collect::<HashMap<_, _>>()
        });
        let trace = needs("ruleTrace").then(|| {
            json!({
                "rewrite": self.rewrite, "map": self.map, "matchedRuleIds": self.matched,
            })
        });
        let body = needs("responseBody")
            .then(read_body)
            .transpose()
            .map(|v| v.map(Value::String));
        let document = if assertions
            .iter()
            .any(|a| a.subject == "responseBody" && a.path.is_some())
        {
            body.as_ref()
                .map_err(|error| *error)
                .and_then(|value| {
                    value
                        .as_ref()
                        .and_then(Value::as_str)
                        .ok_or("Response body unavailable.")
                })
                .and_then(|text| {
                    serde_json::from_str::<Value>(text)
                        .map_err(|_| "Response body is not valid JSON.")
                })
        } else {
            Err("No JSON document requested.")
        };
        let mut results = Vec::with_capacity(assertions.len());
        for assertion in assertions {
            let path = assertion.path.as_deref().unwrap_or_default();
            let observation: Result<PathResolution, &'static str> = match assertion.subject.as_str()
            {
                "requestHeader" => self
                    .request
                    .as_ref()
                    .map(|headers| {
                        headers
                            .get(&path.to_ascii_lowercase())
                            .cloned()
                            .map_or(PathResolution::Missing, PathResolution::Single)
                    })
                    .ok_or("Request headers unavailable."),
                "responseHeader" => self
                    .response
                    .as_ref()
                    .map(|headers| {
                        headers
                            .get(&path.to_ascii_lowercase())
                            .cloned()
                            .map_or(PathResolution::Missing, PathResolution::Single)
                    })
                    .ok_or("Response headers unavailable."),
                "queryParam" => query
                    .as_ref()
                    .map(|pairs| {
                        pairs
                            .get(path)
                            .cloned()
                            .map_or(PathResolution::Missing, PathResolution::Single)
                    })
                    .map_err(|_| "Request URL is invalid."),
                "responseBody" if assertion.path.is_some() => {
                    document.as_ref().map_err(|error| *error).and_then(|root| {
                        resolve_json_path(
                            root,
                            assertion.path.as_deref().unwrap_or_default(),
                            PathCapability::LegacySingleField,
                        )
                        .map_err(|_| "Response body path is invalid.")
                    })
                }
                "responseBody" => body
                    .as_ref()
                    .map(|value| {
                        value.as_ref().map_or(PathResolution::Missing, |value| {
                            PathResolution::Single(value.clone())
                        })
                    })
                    .map_err(|error| *error),
                "ruleTrace" if self.request.is_none() => Err("Captured rule trace unavailable."),
                "ruleTrace" => Ok(match (trace.as_ref(), assertion.path.as_deref()) {
                    (Some(root), Some(path)) => {
                        resolve_json_path(root, path, PathCapability::LegacySingleField)
                            .unwrap_or(PathResolution::Missing)
                    }
                    (Some(root), None) => PathResolution::Single(root.clone()),
                    (None, _) => PathResolution::Missing,
                }),
                "status" => self
                    .status
                    .as_ref()
                    .map(|value| PathResolution::Single(value.clone()))
                    .ok_or("Response status unavailable."),
                "durationMs" => Ok(PathResolution::Single(self.duration.clone())),
                _ => Err("Unknown assertion subject."),
            };

            let (passed, message, actual, evidence_error) = match observation {
                Err(error) => (false, error.to_string(), None, true),
                Ok(resolution) => match shared_assertion(assertion) {
                    None => (
                        false,
                        "Unknown assertion subject or operator.".into(),
                        None,
                        true,
                    ),
                    Some(shared) => match evaluate_shared_assertion(
                        &shared,
                        resolution.clone(),
                        ComparisonPolicy::LegacyDesktop,
                    ) {
                        Err(error) => (false, error.to_string(), None, true),
                        Ok(outcome) => {
                            let resolution_error = matches!(
                                resolution,
                                PathResolution::Multiple { .. } | PathResolution::Unavailable(_)
                            );
                            let (passed, message, actual) =
                                desktop_result(assertion, &outcome, &resolution);
                            (
                                passed,
                                message,
                                actual,
                                resolution_error || outcome.verdict == Verdict::Indeterminate,
                            )
                        }
                    },
                },
            };
            if evidence_error {
                if matches!(status.as_str(), "passed" | "assertion_failed") {
                    *status = "insufficient_evidence".into();
                }
            } else if !passed && status == "passed" {
                *status = "assertion_failed".into();
            }
            results.push(AutomationAssertionResult {
                id: assertion.id.clone(),
                subject: assertion.subject.clone(),
                path: assertion.path.clone(),
                passed,
                message,
                actual,
            });
        }
        results
    }
}

fn shared_assertion(assertion: &AutomationAssertion) -> Option<SharedAssertion> {
    let subject = Subject::parse(&assertion.subject)?;
    let operator = match assertion.operator.as_str() {
        "equals" => Operator::Equals,
        "contains" => Operator::Contains,
        "exists" => Operator::Exists,
        "notExists" => Operator::NotExists,
        "gte" => Operator::Gte,
        "lte" => Operator::Lte,
        _ => return None,
    };
    let expected = assertion
        .expected
        .as_ref()
        .map_or(ExpectedValue::Absent, |value| {
            ExpectedValue::Present(value.clone())
        });
    Some(SharedAssertion {
        id: assertion.id.clone(),
        subject,
        path: assertion.path.clone(),
        operator,
        expected,
    })
}

fn desktop_result(
    assertion: &AutomationAssertion,
    outcome: &EvaluationOutcome,
    resolution: &PathResolution,
) -> (bool, String, Option<Value>) {
    match resolution {
        PathResolution::Missing => (
            outcome.verdict == Verdict::Passed,
            "value does not exist".to_string(),
            None,
        ),
        PathResolution::Single(actual) => match assertion.operator.as_str() {
            "exists" => (
                outcome.verdict == Verdict::Passed,
                "value exists".to_string(),
                Some(actual.clone()),
            ),
            "notExists" => (
                false,
                "value exists but was expected to be absent".to_string(),
                Some(actual.clone()),
            ),
            operator => {
                let passed = outcome.verdict == Verdict::Passed;
                if passed {
                    (true, "assertion passed".to_string(), Some(actual.clone()))
                } else {
                    let expected = assertion.expected.as_ref().unwrap_or(&Value::Null);
                    (
                        false,
                        format!("expected {operator} {expected}, actual {actual}"),
                        Some(actual.clone()),
                    )
                }
            }
        },
        PathResolution::Multiple { .. } => {
            (false, "value matched multiple results.".to_string(), None)
        }
        PathResolution::Unavailable(reason) => (false, reason.clone(), None),
    }
}
