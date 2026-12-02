use std::{ffi::OsStr, io, os::windows::ffi::OsStrExt};

pub(crate) mod dns;
pub(crate) mod identity;
pub(crate) mod login;
pub(crate) mod pipe;
pub(crate) mod proxy;

pub(crate) fn last_error_if_zero(value: i32) -> io::Result<()> {
    if value == 0 {
        Err(io::Error::last_os_error())
    } else {
        Ok(())
    }
}

pub(crate) fn status(code: u32) -> io::Result<()> {
    if code == 0 {
        Ok(())
    } else {
        Err(io::Error::from_raw_os_error(code as i32))
    }
}

pub(crate) fn wide(value: impl AsRef<OsStr>) -> Vec<u16> {
    value.as_ref().encode_wide().chain(Some(0)).collect()
}

pub(crate) unsafe fn wide_string(pointer: *const u16) -> io::Result<String> {
    if pointer.is_null() {
        return Ok(String::new());
    }
    // Windows returns a NUL-terminated string in each of the APIs that owns this pointer.
    let length = (0..32768)
        .find(|offset| unsafe { *pointer.add(*offset) } == 0)
        .ok_or(io::ErrorKind::InvalidData)?;
    String::from_utf16(unsafe { std::slice::from_raw_parts(pointer, length) })
        .map_err(io::Error::other)
}
