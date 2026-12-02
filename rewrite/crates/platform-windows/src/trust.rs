use std::io::Read;

use flclash_contracts::model::{AppError, ErrorCode};
use sha2::{Digest, Sha256};

use crate::issue;

const MAX_BINARY: u64 = 512 * 1024 * 1024;

pub(crate) fn check_owner(expected: &str, observed: &str) -> Result<(), AppError> {
    if expected == observed {
        Ok(())
    } else {
        Err(issue(ErrorCode::PermissionDenied, "helper", false))
    }
}

pub(crate) struct Sha256Pin([u8; 32]);

impl Sha256Pin {
    pub(crate) fn parse(encoded: &str) -> Result<Self, AppError> {
        if encoded.len() != 64 || !encoded.bytes().all(|byte| byte.is_ascii_hexdigit()) {
            return Err(signature_error());
        }
        let mut pin = [0; 32];
        for (slot, offset) in pin.iter_mut().zip((0..64).step_by(2)) {
            *slot = u8::from_str_radix(&encoded[offset..offset + 2], 16)
                .map_err(|_| signature_error())?;
        }
        Ok(Self(pin))
    }

    pub(crate) fn verify(&self, reader: impl Read) -> Result<(), AppError> {
        if digest(reader)? != self.0 {
            return Err(signature_error());
        }
        Ok(())
    }

    pub(crate) fn encode_reader(reader: impl Read) -> Result<String, AppError> {
        use std::fmt::Write;

        let mut encoded = String::with_capacity(64);
        for byte in digest(reader)? {
            write!(encoded, "{byte:02x}").expect("format SHA-256 into a string");
        }
        Ok(encoded)
    }
}

fn digest(reader: impl Read) -> Result<[u8; 32], AppError> {
    let mut reader = reader.take(MAX_BINARY + 1);
    let mut hasher = Sha256::new();
    let mut buffer = [0; 64 * 1024];
    loop {
        let size = reader.read(&mut buffer).map_err(|_| signature_error())?;
        if size == 0 {
            break;
        }
        hasher.update(&buffer[..size]);
    }
    if reader.limit() == 0 {
        return Err(signature_error());
    }
    Ok(hasher.finalize().into())
}

pub(crate) fn signature_error() -> AppError {
    issue(ErrorCode::SignatureInvalid, "bundle", false)
}

#[cfg(test)]
#[path = "trust_tests.rs"]
mod tests;
