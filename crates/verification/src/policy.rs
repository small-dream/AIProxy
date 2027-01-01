use std::cmp::Ordering;

use serde_json::{Number, Value};

use crate::model::ReasonCode;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ComparisonPolicy {
    /// Preserve the existing desktop automation behavior, including its
    /// string/number coercion and f64 precision limits.
    LegacyDesktop,
    /// Preserve the existing CLI verifier behavior: strict JSON value equality,
    /// where integer and floating representations never compare equal.
    CliV1,
    /// Future strict format: no string/number coercion; explicit null is
    /// representable; integer values compare exactly within the JSON integer
    /// range, and mixed integer/float comparisons above 2^53 are indeterminate
    /// instead of silently losing precision.
    StrictTyped,
}

#[derive(Debug, Clone, PartialEq)]
pub(crate) enum Comparison {
    Result(bool),
    Indeterminate(ReasonCode),
}

#[derive(Debug, Clone, PartialEq)]
pub(crate) enum NumericComparison {
    Ordered(Ordering),
    NotNumeric,
    Indeterminate(ReasonCode),
}

pub(crate) fn values_equal(
    actual: &Value,
    expected: &Value,
    policy: ComparisonPolicy,
) -> Comparison {
    match policy {
        ComparisonPolicy::LegacyDesktop => {
            Comparison::Result(legacy_values_equal(actual, expected))
        }
        ComparisonPolicy::CliV1 => Comparison::Result(actual == expected),
        ComparisonPolicy::StrictTyped => strict_values_equal(actual, expected),
    }
}

pub(crate) fn value_contains(
    actual: &Value,
    expected: &Value,
    policy: ComparisonPolicy,
) -> Comparison {
    match policy {
        ComparisonPolicy::LegacyDesktop => match (actual, expected) {
            (Value::String(actual), Value::String(expected)) => {
                Comparison::Result(actual.contains(expected))
            }
            (Value::Array(actual), expected) => Comparison::Result(
                actual
                    .iter()
                    .any(|value| legacy_values_equal(value, expected)),
            ),
            (actual, expected) => {
                Comparison::Result(actual.to_string().contains(&expected.to_string()))
            }
        },
        ComparisonPolicy::CliV1 | ComparisonPolicy::StrictTyped => {
            strict_contains(actual, expected)
        }
    }
}

pub(crate) fn numeric_compare(
    actual: &Value,
    expected: &Value,
    policy: ComparisonPolicy,
) -> NumericComparison {
    match policy {
        ComparisonPolicy::LegacyDesktop => {
            let Some(actual) = legacy_number(actual) else {
                return NumericComparison::NotNumeric;
            };
            let Some(expected) = legacy_number(expected) else {
                return NumericComparison::NotNumeric;
            };
            NumericComparison::Ordered(actual.partial_cmp(&expected).unwrap_or(Ordering::Equal))
        }
        ComparisonPolicy::CliV1 | ComparisonPolicy::StrictTyped => {
            strict_numeric_compare(actual, expected)
        }
    }
}

fn legacy_values_equal(actual: &Value, expected: &Value) -> bool {
    if actual == expected {
        return true;
    }
    if let (Some(actual), Some(expected)) = (actual.as_str(), expected.as_str()) {
        return actual == expected;
    }
    matches!(
        (legacy_number(actual), legacy_number(expected)),
        (Some(actual), Some(expected)) if actual == expected
    )
}

fn legacy_number(value: &Value) -> Option<f64> {
    value
        .as_f64()
        .or_else(|| value.as_str().and_then(|value| value.parse::<f64>().ok()))
}

fn strict_contains(actual: &Value, expected: &Value) -> Comparison {
    match (actual, expected) {
        (Value::String(actual), Value::String(expected)) => {
            Comparison::Result(actual.contains(expected))
        }
        (Value::Array(items), expected) => {
            let mut indeterminate = None;
            for item in items {
                match strict_values_equal(item, expected) {
                    Comparison::Result(true) => return Comparison::Result(true),
                    Comparison::Result(false) => {}
                    Comparison::Indeterminate(reason) => {
                        indeterminate.get_or_insert(reason);
                    }
                }
            }
            indeterminate.map_or(Comparison::Result(false), Comparison::Indeterminate)
        }
        _ => Comparison::Result(false),
    }
}

fn strict_values_equal(actual: &Value, expected: &Value) -> Comparison {
    match (actual, expected) {
        (Value::Number(actual), Value::Number(expected)) => strict_number_equal(actual, expected),
        (Value::Array(actual), Value::Array(expected)) => {
            if actual.len() != expected.len() {
                return Comparison::Result(false);
            }
            let mut indeterminate = None;
            for (actual, expected) in actual.iter().zip(expected.iter()) {
                match strict_values_equal(actual, expected) {
                    Comparison::Result(true) => {}
                    Comparison::Result(false) => return Comparison::Result(false),
                    Comparison::Indeterminate(reason) => {
                        indeterminate.get_or_insert(reason);
                    }
                }
            }
            indeterminate.map_or(Comparison::Result(true), Comparison::Indeterminate)
        }
        (Value::Object(actual), Value::Object(expected)) => {
            if actual.len() != expected.len() {
                return Comparison::Result(false);
            }
            let mut indeterminate = None;
            for (key, actual_value) in actual {
                let Some(expected_value) = expected.get(key) else {
                    return Comparison::Result(false);
                };
                match strict_values_equal(actual_value, expected_value) {
                    Comparison::Result(true) => {}
                    Comparison::Result(false) => return Comparison::Result(false),
                    Comparison::Indeterminate(reason) => {
                        indeterminate.get_or_insert(reason);
                    }
                }
            }
            indeterminate.map_or(Comparison::Result(true), Comparison::Indeterminate)
        }
        _ => Comparison::Result(actual == expected),
    }
}

fn strict_number_equal(actual: &Number, expected: &Number) -> Comparison {
    let (Some(actual_integer), Some(expected_integer)) =
        (integer_as_i128(actual), integer_as_i128(expected))
    else {
        return strict_float_equal(actual, expected);
    };
    if actual_integer == expected_integer {
        return Comparison::Result(true);
    }
    // Both values may still be integers with different representations only in
    // the negative/float space; if both are integers their exact values decide.
    if is_integer(actual) && is_integer(expected) {
        return Comparison::Result(false);
    }
    strict_float_equal(actual, expected)
}

fn strict_float_equal(actual: &Number, expected: &Number) -> Comparison {
    if (is_integer(actual) && integer_precision_risk(actual))
        || (is_integer(expected) && integer_precision_risk(expected))
    {
        return Comparison::Indeterminate(ReasonCode::StrictNumberPrecision);
    }
    match (actual.as_f64(), expected.as_f64()) {
        (Some(actual), Some(expected)) => Comparison::Result(actual == expected),
        _ => Comparison::Result(false),
    }
}

fn strict_numeric_compare(actual: &Value, expected: &Value) -> NumericComparison {
    let (Value::Number(actual), Value::Number(expected)) = (actual, expected) else {
        return NumericComparison::NotNumeric;
    };
    if let (Some(actual_integer), Some(expected_integer)) =
        (integer_as_i128(actual), integer_as_i128(expected))
    {
        return NumericComparison::Ordered(actual_integer.cmp(&expected_integer));
    }
    if (is_integer(actual) && integer_precision_risk(actual))
        || (is_integer(expected) && integer_precision_risk(expected))
    {
        return NumericComparison::Indeterminate(ReasonCode::StrictNumberPrecision);
    }
    match (actual.as_f64(), expected.as_f64()) {
        (Some(actual), Some(expected)) => {
            NumericComparison::Ordered(actual.partial_cmp(&expected).unwrap_or(Ordering::Equal))
        }
        _ => NumericComparison::NotNumeric,
    }
}

fn is_integer(number: &Number) -> bool {
    number.as_i64().is_some() || number.as_u64().is_some()
}

fn integer_as_i128(number: &Number) -> Option<i128> {
    number
        .as_i64()
        .map(i128::from)
        .or_else(|| number.as_u64().map(i128::from))
}

fn integer_precision_risk(number: &Number) -> bool {
    if let Some(value) = number.as_i64() {
        value.unsigned_abs() > (1u64 << 53)
    } else if let Some(value) = number.as_u64() {
        value > (1u64 << 53)
    } else {
        false
    }
}
