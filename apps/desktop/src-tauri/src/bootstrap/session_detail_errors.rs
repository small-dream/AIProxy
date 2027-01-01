//! Stable error classification for desktop session-detail reads.
//!
//! Detail reads have two kinds of failures that need different frontend
//! policies: transient storage contention/IO (safe to retry a bounded number
//! of times) and deterministic decode/structure/missing-fragment failures
//! (retrying the same request cannot help). Uncategorised failures keep the
//! legacy `INTERNAL_ERROR` code and are treated as deterministic.

use std::fmt::Display;

use aiproxy_db::rusqlite::{Error as SqliteError, ErrorCode};
use aiproxy_db::DbError;

pub(crate) const SESSION_DETAIL_BUSY: &str = "SESSION_DETAIL_BUSY";
pub(crate) const SESSION_DETAIL_IO_ERROR: &str = "SESSION_DETAIL_IO_ERROR";
pub(crate) const SESSION_DETAIL_DECODE_ERROR: &str = "SESSION_DETAIL_DECODE_ERROR";
pub(crate) const SESSION_DETAIL_FRAGMENT_NOT_FOUND: &str = "SESSION_DETAIL_FRAGMENT_NOT_FOUND";
pub(crate) const INTERNAL_ERROR: &str = "INTERNAL_ERROR";

pub(crate) fn structured_error(code: &str, message: impl AsRef<str>) -> String {
    serde_json::json!({
        "code": code,
        "message": message.as_ref(),
    })
    .to_string()
}

pub(crate) fn decode_error(field: &str, detail: impl Display) -> String {
    structured_error(
        SESSION_DETAIL_DECODE_ERROR,
        format!("decode session detail field '{field}': {detail}"),
    )
}

pub(crate) fn db_error(context: &str, error: &DbError) -> String {
    let code = classify_db_error(error);
    structured_error(code, format!("{context}: {error}"))
}

pub(crate) fn body_io_error(context: &str, error: &std::io::Error) -> String {
    let code = if error.kind() == std::io::ErrorKind::NotFound {
        SESSION_DETAIL_FRAGMENT_NOT_FOUND
    } else {
        SESSION_DETAIL_IO_ERROR
    };
    structured_error(code, format!("{context}: {error}"))
}

fn classify_db_error(error: &DbError) -> &'static str {
    match error {
        DbError::Io(io) if io.kind() == std::io::ErrorKind::NotFound => {
            SESSION_DETAIL_FRAGMENT_NOT_FOUND
        }
        DbError::Io(_) => SESSION_DETAIL_IO_ERROR,
        DbError::QueryFailed { source, .. } => classify_sqlite_error(source),
        _ => INTERNAL_ERROR,
    }
}

fn classify_sqlite_error(error: &SqliteError) -> &'static str {
    match error {
        SqliteError::SqliteFailure(ffi, _) => match ffi.code {
            ErrorCode::DatabaseBusy | ErrorCode::DatabaseLocked => SESSION_DETAIL_BUSY,
            ErrorCode::SystemIoFailure => SESSION_DETAIL_IO_ERROR,
            ErrorCode::DatabaseCorrupt
            | ErrorCode::NotADatabase
            | ErrorCode::SchemaChanged
            | ErrorCode::TypeMismatch => SESSION_DETAIL_DECODE_ERROR,
            _ => INTERNAL_ERROR,
        },
        SqliteError::InvalidColumnType(..)
        | SqliteError::FromSqlConversionFailure(..)
        | SqliteError::IntegralValueOutOfRange(..)
        | SqliteError::Utf8Error(..)
        | SqliteError::InvalidColumnName(..)
        | SqliteError::InvalidColumnIndex(..) => SESSION_DETAIL_DECODE_ERROR,
        _ => INTERNAL_ERROR,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use aiproxy_db::rusqlite::ffi;
    use aiproxy_db::rusqlite::types::Type;

    fn sqlite_failure(code: ErrorCode) -> DbError {
        DbError::query(
            "read detail",
            SqliteError::SqliteFailure(
                ffi::Error {
                    code,
                    extended_code: std::num::NonZeroI32::new(1).expect("non-zero code"),
                },
                Some("injected".to_string()),
            ),
        )
    }

    fn code_of(payload: &str) -> String {
        serde_json::from_str::<serde_json::Value>(payload).unwrap()["code"]
            .as_str()
            .unwrap()
            .to_string()
    }

    #[test]
    fn busy_and_locked_reads_are_classified_transient() {
        for code in [ErrorCode::DatabaseBusy, ErrorCode::DatabaseLocked] {
            let payload = db_error("load session snapshot", &sqlite_failure(code));
            assert_eq!(code_of(&payload), SESSION_DETAIL_BUSY);
        }
    }

    #[test]
    fn io_failures_are_classified_transient_but_missing_files_are_deterministic() {
        let io_failure = db_error(
            "load session snapshot",
            &sqlite_failure(ErrorCode::SystemIoFailure),
        );
        assert_eq!(code_of(&io_failure), SESSION_DETAIL_IO_ERROR);

        let missing = db_error(
            "read body",
            &DbError::Io(std::io::Error::new(
                std::io::ErrorKind::NotFound,
                "missing body",
            )),
        );
        assert_eq!(code_of(&missing), SESSION_DETAIL_FRAGMENT_NOT_FOUND);
    }

    #[test]
    fn row_decode_and_structural_failures_are_deterministic() {
        let mismatch = db_error(
            "load session snapshot",
            &sqlite_failure(ErrorCode::TypeMismatch),
        );
        assert_eq!(code_of(&mismatch), SESSION_DETAIL_DECODE_ERROR);

        let invalid_column = DbError::query(
            "load session detail",
            SqliteError::InvalidColumnType(0, "status_code".to_string(), Type::Text),
        );
        assert_eq!(
            code_of(&db_error("load session snapshot", &invalid_column)),
            SESSION_DETAIL_DECODE_ERROR
        );

        let corrupt = db_error(
            "load session snapshot",
            &sqlite_failure(ErrorCode::DatabaseCorrupt),
        );
        assert_eq!(code_of(&corrupt), SESSION_DETAIL_DECODE_ERROR);
    }

    #[test]
    fn uncategorised_db_errors_keep_the_legacy_internal_error_code() {
        assert_eq!(
            code_of(&db_error(
                "load session snapshot",
                &DbError::Connection("closed".to_string())
            )),
            INTERNAL_ERROR
        );
        assert_eq!(
            code_of(&db_error(
                "load session snapshot",
                &sqlite_failure(ErrorCode::Unknown)
            )),
            INTERNAL_ERROR
        );
    }
}
