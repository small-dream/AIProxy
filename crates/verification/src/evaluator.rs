use serde_json::Value;

use crate::model::{
    AggregateVerdict, Assertion, AssertionError, EvaluationOutcome, ExpectedValue, Operator,
    PathResolution, ReasonCode, Subject, Verdict,
};
use crate::path::{validate_path, PathCapability, PathError};
use crate::policy::{
    numeric_compare, value_contains, values_equal, Comparison, ComparisonPolicy, NumericComparison,
};

pub fn validate_assertion(
    assertion: &Assertion,
    policy: ComparisonPolicy,
    path_capability: PathCapability,
) -> Result<(), AssertionError> {
    match policy {
        ComparisonPolicy::LegacyDesktop => {
            if matches!(assertion.operator, Operator::DurationRange { .. }) {
                return Err(AssertionError::new(format!(
                    "unsupported assertion operator {}",
                    assertion.operator.as_str()
                )));
            }
            if matches!(
                assertion.operator,
                Operator::Equals | Operator::Contains | Operator::Gte | Operator::Lte
            ) && assertion.expected == ExpectedValue::Absent
            {
                return Err(AssertionError::new(format!(
                    "assertion {} requires expected",
                    assertion.id
                )));
            }
            validate_subject_path(assertion, policy, path_capability)?;
        }
        ComparisonPolicy::CliV1 => validate_cli_assertion(assertion, path_capability)?,
        ComparisonPolicy::StrictTyped => {
            validate_duration_range(assertion)?;
            if matches!(
                assertion.operator,
                Operator::Equals | Operator::Contains | Operator::Gte | Operator::Lte
            ) && assertion.expected == ExpectedValue::Absent
            {
                return Err(AssertionError::new(format!(
                    "assertion {} requires expected",
                    assertion.id
                )));
            }
            validate_subject_path(assertion, policy, path_capability)?;
        }
    }
    Ok(())
}

fn validate_cli_assertion(
    assertion: &Assertion,
    path_capability: PathCapability,
) -> Result<(), AssertionError> {
    match (assertion.subject, assertion.operator) {
        (Subject::Status, Operator::Equals) => match &assertion.expected {
            ExpectedValue::Present(Value::Number(value))
                if value
                    .as_u64()
                    .is_some_and(|status| (100..=599).contains(&status)) =>
            {
                Ok(())
            }
            _ => Err(AssertionError::new(
                "status equals must be between 100 and 599",
            )),
        },
        (Subject::DurationMs, Operator::DurationRange { .. }) => {
            validate_duration_range(assertion)?;
            if assertion.expected != ExpectedValue::Absent {
                return Err(AssertionError::new(
                    "durationMs assertions must not carry an expected value",
                ));
            }
            Ok(())
        }
        (Subject::ResponseBody, Operator::Equals | Operator::Exists | Operator::NotExists) => {
            let Some(path) = assertion.path.as_deref() else {
                return Err(AssertionError::new("jsonPath assertion requires a path"));
            };
            if path.len() > 1024 {
                return Err(AssertionError::new("JSON path exceeds 1024 characters"));
            }
            validate_path(path, path_capability)
                .map_err(|error| invalid_path_error(error, ComparisonPolicy::CliV1))?;
            match assertion.operator {
                Operator::Equals => {
                    if assertion.expected == ExpectedValue::Absent {
                        return Err(AssertionError::new("jsonPath assertion requires equals"));
                    }
                }
                Operator::Exists | Operator::NotExists => {
                    if assertion.expected != ExpectedValue::Absent {
                        return Err(AssertionError::new(
                            "jsonPath exists assertion must not carry expected",
                        ));
                    }
                }
                _ => unreachable!("operator already matched"),
            }
            Ok(())
        }
        (subject, operator) => Err(AssertionError::new(format!(
            "subject {} does not support operator {} in CliV1",
            subject.as_str(),
            operator.as_str()
        ))),
    }
}

fn validate_subject_path(
    assertion: &Assertion,
    policy: ComparisonPolicy,
    path_capability: PathCapability,
) -> Result<(), AssertionError> {
    if matches!(
        assertion.subject,
        Subject::ResponseBody | Subject::RuleTrace
    ) && let Some(path) = assertion.path.as_deref()
    {
        validate_path(path, path_capability).map_err(|error| invalid_path_error(error, policy))?;
    }
    Ok(())
}

fn validate_duration_range(assertion: &Assertion) -> Result<(), AssertionError> {
    let Operator::DurationRange { at_least, at_most } = assertion.operator else {
        return Ok(());
    };
    if at_least.is_none() && at_most.is_none() {
        return Err(AssertionError::new("specify atLeast and/or atMost"));
    }
    if at_least
        .zip(at_most)
        .is_some_and(|(minimum, maximum)| minimum > maximum)
    {
        return Err(AssertionError::new("atLeast must not exceed atMost"));
    }
    Ok(())
}

fn invalid_path_error(error: PathError, policy: ComparisonPolicy) -> AssertionError {
    let message = if policy == ComparisonPolicy::CliV1 {
        format!("invalid JSON path: {error}")
    } else {
        error.to_string()
    };
    AssertionError::new(message)
}

pub fn evaluate_assertion(
    assertion: &Assertion,
    observation: PathResolution,
    policy: ComparisonPolicy,
) -> Result<EvaluationOutcome, AssertionError> {
    match observation {
        PathResolution::Unavailable(reason) => Ok(EvaluationOutcome {
            verdict: Verdict::Indeterminate,
            reason_code: Some(ReasonCode::EvidenceUnavailable(reason)),
            actual: None,
            expected: None,
        }),
        PathResolution::Missing => {
            let (verdict, reason_code) = match assertion.operator {
                Operator::NotExists => (Verdict::Passed, None),
                _ => (Verdict::Failed, Some(ReasonCode::JsonPathMissing)),
            };
            Ok(EvaluationOutcome {
                verdict,
                reason_code,
                actual: None,
                expected: None,
            })
        }
        PathResolution::Multiple { .. } => {
            let (verdict, reason_code) = match assertion.operator {
                Operator::Exists => (Verdict::Passed, None),
                Operator::NotExists => (Verdict::Failed, Some(ReasonCode::JsonPathPresent)),
                _ => (Verdict::Indeterminate, Some(ReasonCode::JsonPathAmbiguous)),
            };
            Ok(EvaluationOutcome {
                verdict,
                reason_code,
                actual: None,
                expected: None,
            })
        }
        PathResolution::Single(actual) => evaluate_single(assertion, actual, policy),
    }
}

fn evaluate_single(
    assertion: &Assertion,
    actual: Value,
    policy: ComparisonPolicy,
) -> Result<EvaluationOutcome, AssertionError> {
    match assertion.operator {
        Operator::Exists => Ok(EvaluationOutcome {
            verdict: Verdict::Passed,
            reason_code: None,
            actual: Some(actual),
            expected: None,
        }),
        Operator::NotExists => Ok(EvaluationOutcome {
            verdict: Verdict::Failed,
            reason_code: Some(ReasonCode::JsonPathPresent),
            actual: Some(actual),
            expected: None,
        }),
        Operator::DurationRange { at_least, at_most } => {
            if at_least.is_none() && at_most.is_none() {
                return Err(AssertionError::new("specify atLeast and/or atMost"));
            }
            let Some(milliseconds) = actual.as_u64() else {
                return Ok(EvaluationOutcome {
                    verdict: Verdict::Failed,
                    reason_code: Some(ReasonCode::ValueMismatch),
                    actual: Some(actual),
                    expected: None,
                });
            };
            let passed = at_least.is_none_or(|minimum| milliseconds >= minimum)
                && at_most.is_none_or(|maximum| milliseconds <= maximum);
            Ok(EvaluationOutcome {
                verdict: if passed {
                    Verdict::Passed
                } else {
                    Verdict::Failed
                },
                reason_code: (!passed).then_some(ReasonCode::DurationOutOfRange),
                actual: Some(actual),
                expected: None,
            })
        }
        Operator::Equals | Operator::Contains | Operator::Gte | Operator::Lte => {
            let expected = expected_value(assertion)?;
            let (passed, indeterminate) = match assertion.operator {
                Operator::Equals => match values_equal(&actual, &expected, policy) {
                    Comparison::Result(passed) => (passed, None),
                    Comparison::Indeterminate(reason) => (false, Some(reason)),
                },
                Operator::Contains => match value_contains(&actual, &expected, policy) {
                    Comparison::Result(passed) => (passed, None),
                    Comparison::Indeterminate(reason) => (false, Some(reason)),
                },
                Operator::Gte | Operator::Lte => {
                    match numeric_compare(&actual, &expected, policy) {
                        NumericComparison::Ordered(order) => {
                            let passed = if assertion.operator == Operator::Gte {
                                order != std::cmp::Ordering::Less
                            } else {
                                order != std::cmp::Ordering::Greater
                            };
                            (passed, None)
                        }
                        NumericComparison::NotNumeric => (false, None),
                        NumericComparison::Indeterminate(reason) => (false, Some(reason)),
                    }
                }
                _ => unreachable!("operator already matched"),
            };
            let (verdict, reason_code) = if let Some(reason) = indeterminate {
                (Verdict::Indeterminate, Some(reason))
            } else if passed {
                (Verdict::Passed, None)
            } else {
                (Verdict::Failed, Some(ReasonCode::ValueMismatch))
            };
            Ok(EvaluationOutcome {
                verdict,
                reason_code,
                actual: Some(actual),
                expected: Some(expected),
            })
        }
    }
}

fn expected_value(assertion: &Assertion) -> Result<Value, AssertionError> {
    match &assertion.expected {
        ExpectedValue::Present(value) => Ok(value.clone()),
        ExpectedValue::Absent => Err(AssertionError::new(format!(
            "assertion {} requires expected",
            assertion.id
        ))),
    }
}

pub fn aggregate_verdict(outcomes: &[EvaluationOutcome]) -> AggregateVerdict {
    if outcomes.is_empty() {
        return AggregateVerdict::NoAssertions;
    }
    if outcomes
        .iter()
        .any(|outcome| outcome.verdict == Verdict::Failed)
    {
        AggregateVerdict::Failed
    } else if outcomes
        .iter()
        .any(|outcome| outcome.verdict == Verdict::Indeterminate)
    {
        AggregateVerdict::Indeterminate
    } else {
        AggregateVerdict::Passed
    }
}

/// Case-insensitive header lookup with last-value-wins semantics, matching the
/// desktop adapter's HashMap collection behavior.
pub fn header_observation(headers: &[(String, Value)], name: &str) -> PathResolution {
    let mut found = None;
    for (key, value) in headers {
        if key.eq_ignore_ascii_case(name) {
            found = Some(value.clone());
        }
    }
    found.map_or(PathResolution::Missing, PathResolution::Single)
}

/// Exact (case-sensitive) query-name lookup with last-value-wins semantics.
pub fn query_observation(pairs: &[(String, String)], name: &str) -> PathResolution {
    let mut found = None;
    for (key, value) in pairs {
        if key == name {
            found = Some(Value::String(value.clone()));
        }
    }
    found.map_or(PathResolution::Missing, PathResolution::Single)
}
