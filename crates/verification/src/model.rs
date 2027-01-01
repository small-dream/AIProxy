use std::fmt;

use serde_json::Value;

/// Observation subject understood by the shared assertions.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Subject {
    Status,
    RequestHeader,
    ResponseHeader,
    ResponseBody,
    QueryParam,
    RuleTrace,
    DurationMs,
}

impl Subject {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Status => "status",
            Self::RequestHeader => "requestHeader",
            Self::ResponseHeader => "responseHeader",
            Self::ResponseBody => "responseBody",
            Self::QueryParam => "queryParam",
            Self::RuleTrace => "ruleTrace",
            Self::DurationMs => "durationMs",
        }
    }

    pub fn parse(value: &str) -> Option<Self> {
        match value {
            "status" => Some(Self::Status),
            "requestHeader" => Some(Self::RequestHeader),
            "responseHeader" => Some(Self::ResponseHeader),
            "responseBody" => Some(Self::ResponseBody),
            "queryParam" => Some(Self::QueryParam),
            "ruleTrace" => Some(Self::RuleTrace),
            "durationMs" => Some(Self::DurationMs),
            _ => None,
        }
    }
}

/// Comparison operator. `DurationRange` carries the CLI's one-assertion range
/// so both bounds stay attached to the same stable assertion id.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Operator {
    Equals,
    Contains,
    Exists,
    NotExists,
    Gte,
    Lte,
    DurationRange {
        at_least: Option<u64>,
        at_most: Option<u64>,
    },
}

impl Operator {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Equals => "equals",
            Self::Contains => "contains",
            Self::Exists => "exists",
            Self::NotExists => "notExists",
            Self::Gte => "gte",
            Self::Lte => "lte",
            Self::DurationRange { .. } => "durationRange",
        }
    }
}

/// Explicit expected value so "no expected value" never gets confused with
/// the JSON literal `null`.
#[derive(Debug, Clone, PartialEq, Default)]
pub enum ExpectedValue {
    #[default]
    Absent,
    Present(Value),
}

impl ExpectedValue {
    pub fn present(value: impl Into<Value>) -> Self {
        Self::Present(value.into())
    }

    pub fn as_option(&self) -> Option<&Value> {
        match self {
            Self::Present(value) => Some(value),
            Self::Absent => None,
        }
    }
}

/// Entry-independent assertion shape. Adapters keep their own wire DTOs.
#[derive(Debug, Clone, PartialEq)]
pub struct Assertion {
    pub id: String,
    pub subject: Subject,
    pub path: Option<String>,
    pub operator: Operator,
    pub expected: ExpectedValue,
}

/// Result of resolving a subject or JSON path. Cardinality is preserved before
/// any operator decides whether multiple matches are ambiguous.
#[derive(Debug, Clone, PartialEq)]
pub enum PathResolution {
    Missing,
    Single(Value),
    Multiple { count: usize, values: Vec<Value> },
    Unavailable(String),
}

/// Subject-level evidence before path resolution.
#[derive(Debug, Clone, PartialEq)]
pub enum Evidence {
    Present(Value),
    Missing,
    Unavailable(String),
}

impl From<Evidence> for PathResolution {
    fn from(value: Evidence) -> Self {
        match value {
            Evidence::Present(value) => Self::Single(value),
            Evidence::Missing => Self::Missing,
            Evidence::Unavailable(reason) => Self::Unavailable(reason),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Verdict {
    Passed,
    Failed,
    Indeterminate,
}

impl Verdict {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Passed => "passed",
            Self::Failed => "failed",
            Self::Indeterminate => "indeterminate",
        }
    }
}

/// Stable reason codes understood by both existing adapters. Entry-specific
/// evidence reasons (for example `BODY_TRUNCATED`) are preserved verbatim in
/// [`ReasonCode::EvidenceUnavailable`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ReasonCode {
    ValueMismatch,
    JsonPathMissing,
    JsonPathPresent,
    JsonPathAmbiguous,
    DurationOutOfRange,
    StrictNumberPrecision,
    EvidenceUnavailable(String),
}

impl ReasonCode {
    pub fn as_str(&self) -> &str {
        match self {
            Self::ValueMismatch => "VALUE_MISMATCH",
            Self::JsonPathMissing => "JSON_PATH_MISSING",
            Self::JsonPathPresent => "JSON_PATH_PRESENT",
            Self::JsonPathAmbiguous => "JSON_PATH_AMBIGUOUS",
            Self::DurationOutOfRange => "DURATION_OUT_OF_RANGE",
            Self::StrictNumberPrecision => "STRICT_NUMBER_PRECISION",
            Self::EvidenceUnavailable(reason) => reason,
        }
    }
}

/// Structured result. Display strings, redaction and whether actual/expected
/// values are emitted belong to each entry point.
#[derive(Debug, Clone, PartialEq)]
pub struct EvaluationOutcome {
    pub verdict: Verdict,
    pub reason_code: Option<ReasonCode>,
    pub actual: Option<Value>,
    pub expected: Option<Value>,
}

/// Aggregate result for a set of assertions. Empty assertion sets are explicit.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AggregateVerdict {
    NoAssertions,
    Passed,
    Failed,
    Indeterminate,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AssertionError(pub String);

impl AssertionError {
    pub fn new(message: impl Into<String>) -> Self {
        Self(message.into())
    }
}

impl fmt::Display for AssertionError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(&self.0)
    }
}

impl std::error::Error for AssertionError {}
