//! Frozen compatibility fixtures for WP-01A.
//!
//! Every row names the policy, path capability, expected verdict, stable reason
//! code and whether structured actual/expected values are present. Changing an
//! old-entry expectation requires an explicit bug-fix decision; it must not be
//! caused by unifying the implementations.

use aiproxy_verification::{
    aggregate_verdict, evaluate_assertion, header_observation, query_observation,
    resolve_json_path, validate_assertion, validate_path, AggregateVerdict, Assertion,
    ExpectedValue, Operator, PathCapability, PathResolution, ReasonCode, Subject, Verdict,
};
use serde_json::{json, Value};

#[derive(Debug, Clone, Copy)]
struct Expected {
    verdict: Verdict,
    reason: Option<&'static str>,
    actual: bool,
    expected: bool,
}

const PASSED: Expected = Expected {
    verdict: Verdict::Passed,
    reason: None,
    actual: true,
    expected: true,
};
fn equals_assertion(expected: Value) -> Assertion {
    Assertion {
        id: "equals".to_string(),
        subject: Subject::ResponseBody,
        path: Some("$.value".to_string()),
        operator: Operator::Equals,
        expected: ExpectedValue::Present(expected),
    }
}

fn check_outcome(
    policy: aiproxy_verification::ComparisonPolicy,
    assertion: &Assertion,
    observation: PathResolution,
    want: Expected,
) {
    let outcome = evaluate_assertion(assertion, observation, policy)
        .unwrap_or_else(|error| panic!("{policy:?}: {error}"));
    assert_eq!(
        outcome.verdict, want.verdict,
        "{policy:?}: verdict mismatch for {assertion:?}"
    );
    assert_eq!(
        outcome.reason_code.as_ref().map(ReasonCode::as_str),
        want.reason,
        "{policy:?}: reason mismatch for {assertion:?}"
    );
    assert_eq!(
        outcome.actual.is_some(),
        want.actual,
        "{policy:?}: actual presence mismatch"
    );
    assert_eq!(
        outcome.expected.is_some(),
        want.expected,
        "{policy:?}: expected presence mismatch"
    );
}

fn equal_case(actual: Value, expected: Value, legacy: Expected, cli: Expected, strict: Expected) {
    check_outcome(
        aiproxy_verification::ComparisonPolicy::LegacyDesktop,
        &equals_assertion(expected.clone()),
        PathResolution::Single(actual.clone()),
        legacy,
    );
    check_outcome(
        aiproxy_verification::ComparisonPolicy::CliV1,
        &equals_assertion(expected.clone()),
        PathResolution::Single(actual.clone()),
        cli,
    );
    check_outcome(
        aiproxy_verification::ComparisonPolicy::StrictTyped,
        &equals_assertion(expected),
        PathResolution::Single(actual),
        strict,
    );
}

#[test]
fn numeric_string_and_scalar_equality_matrix() {
    let failed = failed_equals();
    let passed = PASSED;
    let cli_failed = failed_equals();
    let strict_failed = failed_equals();

    equal_case(json!("100"), json!(100), passed, cli_failed, strict_failed);
    equal_case(json!("0100"), json!(100), passed, cli_failed, strict_failed);
    equal_case(
        json!("0100"),
        json!("100"),
        failed,
        cli_failed,
        strict_failed,
    );
    equal_case(
        json!("100.0"),
        json!("100"),
        failed,
        cli_failed,
        strict_failed,
    );
    equal_case(
        json!("100.0"),
        json!(100),
        passed,
        cli_failed,
        strict_failed,
    );
    equal_case(json!("100"), json!("100"), passed, passed, passed);
    equal_case(json!(100), json!(100), passed, passed, passed);
    // StrictTyped compares numeric values mathematically; CliV1 preserves the
    // serde_json integer/float representation distinction.
    equal_case(json!(100), json!(100.0), passed, failed_equals(), passed);
    equal_case(json!(100.0), json!(100), passed, failed_equals(), passed);
    equal_case(json!(true), json!(true), passed, passed, passed);
    equal_case(
        json!(true),
        json!("true"),
        failed,
        failed_equals(),
        failed_equals(),
    );
    equal_case(json!(null), json!(null), passed, passed, passed);
    equal_case(
        json!(null),
        json!("null"),
        failed,
        failed_equals(),
        failed_equals(),
    );
}

fn failed_equals() -> Expected {
    Expected {
        verdict: Verdict::Failed,
        reason: Some("VALUE_MISMATCH"),
        actual: true,
        expected: true,
    }
}

#[test]
fn large_integer_matrix_locks_legacy_precision_risk_and_strict_exactness() {
    let two_53 = 9_007_199_254_740_992u64;
    let two_53_plus_one = two_53 + 1;
    let passed = PASSED;
    let failed = failed_equals();
    let strict_failed = failed_equals();

    equal_case(
        json!(two_53_plus_one),
        json!(two_53_plus_one),
        passed,
        passed,
        passed,
    );
    // Legacy falls back to f64 after the strict comparison fails and therefore
    // accepts two distinct integers above 2^53. CLI and StrictTyped reject.
    equal_case(
        json!(two_53_plus_one),
        json!(two_53),
        passed,
        failed,
        strict_failed,
    );
    equal_case(
        json!(u64::MAX),
        json!(u64::MAX - 1),
        passed,
        failed_equals(),
        failed_equals(),
    );
    equal_case(
        json!(-(two_53_plus_one as i64)),
        json!(-(two_53 as i64)),
        passed,
        failed_equals(),
        failed_equals(),
    );

    let strict_indeterminate = Expected {
        verdict: Verdict::Indeterminate,
        reason: Some("STRICT_NUMBER_PRECISION"),
        actual: true,
        expected: true,
    };
    check_outcome(
        aiproxy_verification::ComparisonPolicy::StrictTyped,
        &equals_assertion(json!(two_53 as f64)),
        PathResolution::Single(json!(two_53_plus_one)),
        strict_indeterminate,
    );
    check_outcome(
        aiproxy_verification::ComparisonPolicy::CliV1,
        &equals_assertion(json!(two_53 as f64)),
        PathResolution::Single(json!(two_53_plus_one)),
        failed,
    );
}

#[test]
fn null_missing_and_unavailable_are_distinct() {
    let not_exists = Assertion {
        id: "absent".to_string(),
        subject: Subject::ResponseBody,
        path: Some("$.value".to_string()),
        operator: Operator::NotExists,
        expected: ExpectedValue::Absent,
    };
    let equals_null = equals_assertion(Value::Null);

    for policy in [
        aiproxy_verification::ComparisonPolicy::LegacyDesktop,
        aiproxy_verification::ComparisonPolicy::CliV1,
        aiproxy_verification::ComparisonPolicy::StrictTyped,
    ] {
        // JSON null is present; only Missing proves absence.
        check_outcome(
            policy,
            &not_exists,
            PathResolution::Single(Value::Null),
            Expected {
                verdict: Verdict::Failed,
                reason: Some("JSON_PATH_PRESENT"),
                actual: true,
                expected: false,
            },
        );
        check_outcome(
            policy,
            &not_exists,
            PathResolution::Missing,
            Expected {
                verdict: Verdict::Passed,
                reason: None,
                actual: false,
                expected: false,
            },
        );
        check_outcome(
            policy,
            &equals_null,
            PathResolution::Single(Value::Null),
            PASSED,
        );
        check_outcome(
            policy,
            &equals_null,
            PathResolution::Missing,
            Expected {
                verdict: Verdict::Failed,
                reason: Some("JSON_PATH_MISSING"),
                actual: false,
                expected: false,
            },
        );
        check_outcome(
            policy,
            &equals_null,
            PathResolution::Unavailable("BODY_NOT_JSON".to_string()),
            Expected {
                verdict: Verdict::Indeterminate,
                reason: Some("BODY_NOT_JSON"),
                actual: false,
                expected: false,
            },
        );
    }

    let exists = Assertion {
        operator: Operator::Exists,
        ..not_exists.clone()
    };
    for policy in [
        aiproxy_verification::ComparisonPolicy::LegacyDesktop,
        aiproxy_verification::ComparisonPolicy::CliV1,
        aiproxy_verification::ComparisonPolicy::StrictTyped,
    ] {
        check_outcome(
            policy,
            &exists,
            PathResolution::Unavailable("BODY_TRUNCATED".to_string()),
            Expected {
                verdict: Verdict::Indeterminate,
                reason: Some("BODY_TRUNCATED"),
                actual: false,
                expected: false,
            },
        );
    }
}

#[test]
fn wildcard_cardinality_and_operator_semantics() {
    let root = json!({
        "items": [{"id": 1}, {"id": 2}],
        "single": [{"id": 7}],
        "empty": []
    });
    let multiple = resolve_json_path(&root, "$.items[*].id", PathCapability::CliJsonPath).unwrap();
    assert_eq!(
        multiple,
        PathResolution::Multiple {
            count: 2,
            values: vec![json!(1), json!(2)]
        }
    );
    let single = resolve_json_path(&root, "$.single[*].id", PathCapability::CliJsonPath).unwrap();
    assert_eq!(single, PathResolution::Single(json!(7)));
    let missing = resolve_json_path(&root, "$.empty[*].id", PathCapability::CliJsonPath).unwrap();
    assert_eq!(missing, PathResolution::Missing);

    let exists = Assertion {
        id: "exists".to_string(),
        subject: Subject::ResponseBody,
        path: Some("$.items[*].id".to_string()),
        operator: Operator::Exists,
        expected: ExpectedValue::Absent,
    };
    let not_exists = Assertion {
        operator: Operator::NotExists,
        ..exists.clone()
    };
    let equals = Assertion {
        id: "equals".to_string(),
        subject: Subject::ResponseBody,
        path: Some("$.items[*].id".to_string()),
        operator: Operator::Equals,
        expected: ExpectedValue::present(json!(1)),
    };
    // Wildcards are accepted only under the explicit JSONPath capability. The
    // legacy desktop and strict single-field capabilities reject the path at
    // validation instead of treating it as Missing.
    assert!(validate_assertion(
        &equals,
        aiproxy_verification::ComparisonPolicy::LegacyDesktop,
        PathCapability::LegacySingleField,
    )
    .is_err());
    assert!(validate_assertion(
        &equals,
        aiproxy_verification::ComparisonPolicy::StrictTyped,
        PathCapability::StrictSingleField,
    )
    .is_err());
    let cli = aiproxy_verification::ComparisonPolicy::CliV1;
    validate_assertion(&equals, cli, PathCapability::CliJsonPath).unwrap();

    check_outcome(
        cli,
        &exists,
        multiple.clone(),
        Expected {
            verdict: Verdict::Passed,
            reason: None,
            actual: false,
            expected: false,
        },
    );
    check_outcome(
        cli,
        &not_exists,
        multiple.clone(),
        Expected {
            verdict: Verdict::Failed,
            reason: Some("JSON_PATH_PRESENT"),
            actual: false,
            expected: false,
        },
    );
    check_outcome(
        cli,
        &equals,
        multiple.clone(),
        Expected {
            verdict: Verdict::Indeterminate,
            reason: Some("JSON_PATH_AMBIGUOUS"),
            actual: false,
            expected: false,
        },
    );
    // A wildcard path with exactly one match still compares that value.
    let equals_single = Assertion {
        expected: ExpectedValue::present(json!(7)),
        ..equals.clone()
    };
    check_outcome(cli, &equals_single, single.clone(), PASSED);
    check_outcome(
        cli,
        &equals,
        missing.clone(),
        Expected {
            verdict: Verdict::Failed,
            reason: Some("JSON_PATH_MISSING"),
            actual: false,
            expected: false,
        },
    );
}

#[test]
fn path_capabilities_and_illegal_paths() {
    let root = json!({"items": [{"id": 1}, {"id": 7}], "count": 3});

    for path in [
        "count",
        "$.count",
        "$count",
        "$",
        "$.items[0].id",
        "items[0]",
        "$['items'][0]['id']",
    ] {
        validate_path(path, PathCapability::LegacySingleField)
            .unwrap_or_else(|error| panic!("legacy path {path:?} rejected: {error}"));
    }
    for path in ["$.items[*].id", "$.items[bad]", "", "."] {
        assert!(
            validate_path(path, PathCapability::LegacySingleField).is_err(),
            "legacy path {path:?} must be rejected"
        );
    }
    for path in [
        "$.count",
        "$",
        "$.items[*].id",
        "$['items'][0]['id']",
        "$[01]",
    ] {
        validate_path(path, PathCapability::CliJsonPath)
            .unwrap_or_else(|error| panic!("CLI path {path:?} rejected: {error}"));
    }
    for path in [
        "count",
        "$.",
        "$[-1]",
        "$[name]",
        "$['ab'",
        "$..ab",
        "ab.ab_test",
    ] {
        assert!(
            validate_path(path, PathCapability::CliJsonPath).is_err(),
            "CLI path {path:?} must be rejected"
        );
    }
    assert!(validate_path("count", PathCapability::StrictSingleField).is_err());
    assert!(validate_path("$.count", PathCapability::StrictSingleField).is_ok());
    assert!(validate_path("$.items[*].id", PathCapability::StrictSingleField).is_err());

    assert_eq!(
        resolve_json_path(&root, "items[0].id", PathCapability::LegacySingleField).unwrap(),
        PathResolution::Single(json!(1))
    );
    assert_eq!(
        resolve_json_path(&root, "$['items'][0]['id']", PathCapability::CliJsonPath).unwrap(),
        PathResolution::Single(json!(1))
    );
    assert_eq!(
        resolve_json_path(&root, "$", PathCapability::LegacySingleField).unwrap(),
        PathResolution::Single(root.clone())
    );
    assert_eq!(
        resolve_json_path(&root, "$", PathCapability::CliJsonPath).unwrap(),
        PathResolution::Single(root.clone())
    );
    assert_eq!(
        resolve_json_path(&root, "$.missing", PathCapability::CliJsonPath).unwrap(),
        PathResolution::Missing
    );
}

#[test]
fn header_names_are_case_insensitive_and_query_names_are_case_sensitive() {
    let headers = vec![
        ("X-Test".to_string(), json!("first")),
        ("x-test".to_string(), json!("last")),
    ];
    assert_eq!(
        header_observation(&headers, "X-TEST"),
        PathResolution::Single(json!("last"))
    );
    assert_eq!(
        header_observation(&headers, "missing"),
        PathResolution::Missing
    );

    let pairs = vec![
        ("orderId".to_string(), "7".to_string()),
        ("orderid".to_string(), "9".to_string()),
        ("orderId".to_string(), "11".to_string()),
    ];
    assert_eq!(
        query_observation(&pairs, "orderId"),
        PathResolution::Single(json!("11"))
    );
    assert_eq!(
        query_observation(&pairs, "orderid"),
        PathResolution::Single(json!("9"))
    );
    assert_eq!(
        query_observation(&pairs, "ORDERID"),
        PathResolution::Missing
    );
}

#[test]
fn duration_ranges_are_inclusive_and_validation_rejects_bad_bounds() {
    let assertion = Assertion {
        id: "duration".to_string(),
        subject: Subject::DurationMs,
        path: None,
        operator: Operator::DurationRange {
            at_least: Some(10),
            at_most: Some(20),
        },
        expected: ExpectedValue::Absent,
    };
    validate_assertion(
        &assertion,
        aiproxy_verification::ComparisonPolicy::CliV1,
        PathCapability::CliJsonPath,
    )
    .unwrap();

    for (actual, verdict, reason) in [
        (9u64, Verdict::Failed, Some("DURATION_OUT_OF_RANGE")),
        (10, Verdict::Passed, None),
        (15, Verdict::Passed, None),
        (20, Verdict::Passed, None),
        (21, Verdict::Failed, Some("DURATION_OUT_OF_RANGE")),
    ] {
        let outcome = evaluate_assertion(
            &assertion,
            PathResolution::Single(json!(actual)),
            aiproxy_verification::ComparisonPolicy::CliV1,
        )
        .unwrap();
        assert_eq!(outcome.verdict, verdict, "duration {actual}");
        assert_eq!(
            outcome.reason_code.as_ref().map(ReasonCode::as_str),
            reason,
            "duration {actual}"
        );
        assert_eq!(outcome.actual, Some(json!(actual)));
        assert_eq!(outcome.expected, None);
    }

    for (operator, expected_error) in [
        (
            Operator::DurationRange {
                at_least: None,
                at_most: None,
            },
            "specify atLeast and/or atMost",
        ),
        (
            Operator::DurationRange {
                at_least: Some(20),
                at_most: Some(10),
            },
            "atLeast must not exceed atMost",
        ),
    ] {
        let invalid = Assertion {
            operator,
            ..assertion.clone()
        };
        let error = validate_assertion(
            &invalid,
            aiproxy_verification::ComparisonPolicy::CliV1,
            PathCapability::CliJsonPath,
        )
        .unwrap_err();
        assert_eq!(error.to_string(), expected_error);
    }

    let integer_duration = evaluate_assertion(
        &assertion,
        PathResolution::Single(json!(15.5)),
        aiproxy_verification::ComparisonPolicy::CliV1,
    )
    .unwrap();
    assert_eq!(integer_duration.verdict, Verdict::Failed);
    assert_eq!(
        integer_duration
            .reason_code
            .as_ref()
            .map(ReasonCode::as_str),
        Some("VALUE_MISMATCH")
    );
}

#[test]
fn validation_preserves_policy_capabilities_and_missing_expected_null() {
    let legacy_missing_expected = Assertion {
        id: "bad".to_string(),
        subject: Subject::ResponseBody,
        path: Some("$.value".to_string()),
        operator: Operator::Equals,
        expected: ExpectedValue::Absent,
    };
    for policy in [
        aiproxy_verification::ComparisonPolicy::LegacyDesktop,
        aiproxy_verification::ComparisonPolicy::CliV1,
        aiproxy_verification::ComparisonPolicy::StrictTyped,
    ] {
        assert!(validate_assertion(
            &legacy_missing_expected,
            policy,
            PathCapability::CliJsonPath
        )
        .is_err());
    }

    let bad_path = Assertion {
        id: "bad-path".to_string(),
        subject: Subject::ResponseBody,
        path: Some("$.items[bad]".to_string()),
        operator: Operator::Exists,
        expected: ExpectedValue::Absent,
    };
    let error = validate_assertion(
        &bad_path,
        aiproxy_verification::ComparisonPolicy::LegacyDesktop,
        PathCapability::LegacySingleField,
    )
    .unwrap_err();
    assert!(error.to_string().contains("array index"), "{error}");
    assert!(validate_assertion(
        &bad_path,
        aiproxy_verification::ComparisonPolicy::CliV1,
        PathCapability::CliJsonPath
    )
    .is_err());

    let desktop_header = Assertion {
        id: "header".to_string(),
        subject: Subject::RequestHeader,
        path: Some("X-Test".to_string()),
        operator: Operator::Equals,
        expected: ExpectedValue::present("value"),
    };
    assert!(validate_assertion(
        &desktop_header,
        aiproxy_verification::ComparisonPolicy::LegacyDesktop,
        PathCapability::LegacySingleField
    )
    .is_ok());
    assert!(validate_assertion(
        &desktop_header,
        aiproxy_verification::ComparisonPolicy::CliV1,
        PathCapability::CliJsonPath
    )
    .is_err());

    let status = Assertion {
        id: "status".to_string(),
        subject: Subject::Status,
        path: None,
        operator: Operator::Equals,
        expected: ExpectedValue::present(json!(200)),
    };
    assert!(validate_assertion(
        &status,
        aiproxy_verification::ComparisonPolicy::CliV1,
        PathCapability::CliJsonPath
    )
    .is_ok());
    let bad_status = Assertion {
        expected: ExpectedValue::present(json!(99)),
        ..status
    };
    assert!(validate_assertion(
        &bad_status,
        aiproxy_verification::ComparisonPolicy::CliV1,
        PathCapability::CliJsonPath
    )
    .is_err());
}

#[test]
fn empty_and_mixed_assertion_sets_have_explicit_aggregation() {
    let passed = aiproxy_verification::EvaluationOutcome {
        verdict: Verdict::Passed,
        reason_code: None,
        actual: Some(json!("ok")),
        expected: Some(json!("ok")),
    };
    let failed = aiproxy_verification::EvaluationOutcome {
        verdict: Verdict::Failed,
        reason_code: Some(ReasonCode::ValueMismatch),
        actual: Some(json!(1)),
        expected: Some(json!(2)),
    };
    let indeterminate = aiproxy_verification::EvaluationOutcome {
        verdict: Verdict::Indeterminate,
        reason_code: Some(ReasonCode::EvidenceUnavailable("BODY_NOT_JSON".to_string())),
        actual: None,
        expected: None,
    };

    assert_eq!(aggregate_verdict(&[]), AggregateVerdict::NoAssertions);
    assert_eq!(
        aggregate_verdict(std::slice::from_ref(&passed)),
        AggregateVerdict::Passed
    );
    assert_eq!(
        aggregate_verdict(&[passed.clone(), indeterminate.clone()]),
        AggregateVerdict::Indeterminate
    );
    assert_eq!(
        aggregate_verdict(&[passed, indeterminate, failed]),
        AggregateVerdict::Failed
    );
}
