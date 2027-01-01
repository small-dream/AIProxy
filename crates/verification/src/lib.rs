//! Shared assertion evaluation for AIProxy verification entry points.
//!
//! The crate owns the comparison policy, JSON path resolution and structured
//! verdict model. Entry points keep their own DTOs, evidence loading, report
//! formatting and redaction boundaries; they explicitly select a
//! [`ComparisonPolicy`] and [`PathCapability`] when evaluating assertions.

mod evaluator;
mod model;
mod path;
mod policy;

pub use evaluator::{
    aggregate_verdict, evaluate_assertion, header_observation, query_observation,
    validate_assertion,
};
pub use model::{
    AggregateVerdict, Assertion, AssertionError, EvaluationOutcome, Evidence, ExpectedValue,
    Operator, PathResolution, ReasonCode, Subject, Verdict,
};
pub use path::{
    match_path_segments, resolve_json_path, validate_path, PathCapability, PathError, PathSegment,
};
pub use policy::ComparisonPolicy;
