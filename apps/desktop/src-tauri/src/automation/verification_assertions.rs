use std::collections::HashMap;

use aiproxy_proxy_core::{
    read_json_field, BodyCaptureState, BodyLayerSource, MapTrace, OfflineEvaluationResult,
    OfflineHeader, ProxyHeaderEntry, ProxySessionDetail, RewriteTrace,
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
        assertions
            .iter()
            .map(|a| {
                let path = a.path.as_deref().unwrap_or_default();
                let observation = match a.subject.as_str() {
                    "requestHeader" => self
                        .request
                        .as_ref()
                        .map(|h| h.get(&path.to_ascii_lowercase()))
                        .ok_or("Request headers unavailable."),
                    "responseHeader" => self
                        .response
                        .as_ref()
                        .map(|h| h.get(&path.to_ascii_lowercase()))
                        .ok_or("Response headers unavailable."),
                    "queryParam" => query
                        .as_ref()
                        .map(|pairs| pairs.get(path))
                        .map_err(|_| "Request URL is invalid."),
                    "responseBody" if a.path.is_some() => {
                        document.as_ref().map(|v| field(v, path)).map_err(|e| *e)
                    }
                    "responseBody" => body.as_ref().map(Option::as_ref).map_err(|e| *e),
                    "ruleTrace" if self.request.is_none() => {
                        Err("Captured rule trace unavailable.")
                    }
                    "ruleTrace" => Ok(trace.as_ref().and_then(|v| field(v, path))),
                    "status" => self
                        .status
                        .as_ref()
                        .map(Some)
                        .ok_or("Response status unavailable."),
                    "durationMs" => Ok(Some(&self.duration)),
                    _ => Err("Unknown assertion subject."),
                };
                let result = evaluate_assertion(a, observation);
                if observation.is_err() && matches!(status.as_str(), "passed" | "assertion_failed")
                {
                    *status = "insufficient_evidence".into();
                } else if !result.passed && status == "passed" {
                    *status = "assertion_failed".into();
                }
                result
            })
            .collect()
    }
}

// Field paths were validated against the Rewrite grammar at the API boundary.
fn field<'a>(root: &'a Value, path: &str) -> Option<&'a Value> {
    match path.trim() {
        "" | "$" => Some(root),
        path => read_json_field(root, path),
    }
}

// Only Ok(None) proves absence. A JSON null is still a present value.
fn evaluate_assertion(
    assertion: &AutomationAssertion,
    observation: Result<Option<&Value>, &'static str>,
) -> AutomationAssertionResult {
    let expected = assertion.expected.as_ref().unwrap_or(&Value::Null);
    let (passed, message) = match (observation, assertion.operator.as_str()) {
        (Err(error), _) => (false, error.to_string()),
        (Ok(None), "notExists") => (true, "value does not exist".into()),
        (Ok(None), _) => (false, "value does not exist".into()),
        (Ok(Some(_)), "notExists") => (false, "value exists but was expected to be absent".into()),
        (Ok(Some(_)), "exists") => (true, "value exists".into()),
        (Ok(Some(actual)), operator) => {
            let passed = match operator {
                "equals" => values_equal(actual, expected),
                "contains" => value_contains(actual, expected),
                "gte" => numeric_compare(actual, expected).is_some_and(|value| value >= 0),
                "lte" => numeric_compare(actual, expected).is_some_and(|value| value <= 0),
                _ => false,
            };
            let message = if passed {
                "assertion passed".to_string()
            } else {
                format!("expected {operator} {expected}, actual {actual}")
            };
            (passed, message)
        }
    };
    AutomationAssertionResult {
        id: assertion.id.clone(),
        subject: assertion.subject.clone(),
        path: assertion.path.clone(),
        passed,
        message,
        actual: observation.ok().flatten().cloned(),
    }
}

fn values_equal(actual: &Value, expected: &Value) -> bool {
    if actual == expected {
        return true;
    }
    if let (Some(actual), Some(expected)) = (actual.as_str(), expected.as_str()) {
        return actual == expected;
    }
    let actual_number = actual
        .as_f64()
        .or_else(|| actual.as_str().and_then(|value| value.parse::<f64>().ok()));
    let expected_number = expected.as_f64().or_else(|| {
        expected
            .as_str()
            .and_then(|value| value.parse::<f64>().ok())
    });
    matches!((actual_number, expected_number), (Some(actual), Some(expected)) if actual == expected)
}

fn value_contains(actual: &Value, expected: &Value) -> bool {
    match (actual, expected) {
        (Value::String(actual), Value::String(expected)) => actual.contains(expected),
        (Value::Array(actual), expected) => {
            actual.iter().any(|value| values_equal(value, expected))
        }
        (actual, expected) => actual.to_string().contains(&expected.to_string()),
    }
}

fn numeric_compare(actual: &Value, expected: &Value) -> Option<i32> {
    let actual = actual
        .as_f64()
        .or_else(|| actual.as_str().and_then(|value| value.parse::<f64>().ok()))?;
    let expected = expected.as_f64().or_else(|| {
        expected
            .as_str()
            .and_then(|value| value.parse::<f64>().ok())
    })?;
    Some(if actual > expected {
        1
    } else if actual < expected {
        -1
    } else {
        0
    })
}
