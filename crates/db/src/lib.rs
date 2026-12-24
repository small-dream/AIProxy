pub mod ai;
pub mod automation;
pub mod body_store;
pub mod capture_runs;
pub mod collections;
pub mod connection;
pub mod environments;
pub mod error;
pub mod insights;
mod numeric;
pub mod protobuf;
pub mod rules;
pub mod schema;
pub mod session_completion;
pub mod session_search;
pub mod sessions;
pub mod test_timelines;
pub mod workspaces;

#[cfg(test)]
mod error_propagation_tests;

pub use error::DbError;
pub use protobuf::{DescriptorSetRow, SessionBindingRow};
pub use rusqlite;
pub use sessions::{SessionDetailRow, SessionSummaryRow, WsMessageRow};
