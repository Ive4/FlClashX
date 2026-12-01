pub(crate) mod app;
pub(crate) mod network;

use crate::issue;
use flclash_contracts::model::{AppError, ErrorCode};

const OK: i32 = 0;
const MISSING: i32 = 1;
const CONFLICT: i32 = 2;
const DENIED: i32 = 3;
const UNSUPPORTED: i32 = 4;
const INVALID: i32 = 5;
const SIGNATURE_INVALID: i32 = 7;

fn native_error(status: i32, field: &str) -> AppError {
    let (code, retryable) = match status {
        CONFLICT => (ErrorCode::VersionConflict, true),
        DENIED => (ErrorCode::PermissionDenied, false),
        UNSUPPORTED => (ErrorCode::UnsupportedConfig, false),
        INVALID => (ErrorCode::ValidationFailed, false),
        SIGNATURE_INVALID => (ErrorCode::SignatureInvalid, false),
        _ => (ErrorCode::NetworkUnavailable, true),
    };
    issue(code, field, retryable)
}
