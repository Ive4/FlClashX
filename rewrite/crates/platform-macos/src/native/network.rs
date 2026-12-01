use super::{CONFLICT, INVALID, MISSING, OK, native_error};
use crate::system_state::{NetworkPort, Protocol, ServiceId, Update, WriteError};
use core_foundation_sys::{
    base::CFRelease,
    data::{CFDataGetBytePtr, CFDataGetLength, CFDataRef},
};
use flclash_contracts::model::AppError;
use plist::{Dictionary, Value};
use std::{
    ffi::{CString, c_char},
    io::Cursor,
    ptr, slice,
};

unsafe extern "C" {
    fn flc_mac_network_write_access() -> i32;
    fn flc_mac_copy_active_services(result: *mut CFDataRef) -> i32;
    fn flc_mac_copy_network_config(
        service: *const c_char,
        protocol: i32,
        result: *mut CFDataRef,
    ) -> i32;
    fn flc_mac_replace_network_config(
        service: *const c_char,
        protocol: i32,
        expected: *const u8,
        expected_len: usize,
        replacement: *const u8,
        replacement_len: usize,
        activation_pending: *mut bool,
    ) -> i32;
}

/// SystemConfiguration access at the caller's existing privilege level.
pub struct MacNetwork;

impl MacNetwork {
    /// Test whether this process can lock network preferences without prompting or writing.
    pub fn check_write_access(&self) -> Result<(), AppError> {
        let code = unsafe { flc_mac_network_write_access() };
        if code == OK {
            Ok(())
        } else {
            Err(native_error(code, "systemProxy"))
        }
    }
}

impl NetworkPort for MacNetwork {
    fn active_services(&self) -> Result<Vec<ServiceId>, AppError> {
        let mut data = ptr::null();
        let code = unsafe { flc_mac_copy_active_services(&mut data) };
        let field = "networkService";
        if code != OK {
            return Err(native_error(code, field));
        }
        let list = decode(data, field)?;
        list.into_array()
            .ok_or_else(|| native_error(INVALID, field))?
            .into_iter()
            .map(|value| {
                value
                    .into_string()
                    .map(ServiceId)
                    .ok_or_else(|| native_error(INVALID, field))
            })
            .collect()
    }

    fn read(
        &self,
        service: &ServiceId,
        protocol: Protocol,
    ) -> Result<Option<Dictionary>, AppError> {
        let field = protocol.field();
        let service = CString::new(service.0.as_str()).map_err(|_| native_error(INVALID, field))?;
        let mut data = ptr::null();
        let code = unsafe {
            flc_mac_copy_network_config(service.as_ptr(), protocol_id(protocol), &mut data)
        };
        match code {
            OK => decode(data, field)?
                .into_dictionary()
                .map(Some)
                .ok_or_else(|| native_error(INVALID, field)),
            MISSING => Ok(None),
            _ => Err(native_error(code, field)),
        }
    }

    fn compare_and_set(
        &self,
        service: &ServiceId,
        protocol: Protocol,
        expected: &Dictionary,
        replacement: &Dictionary,
    ) -> Result<Update, WriteError> {
        let field = protocol.field();
        let invalid = || WriteError::Unchanged(native_error(INVALID, field));
        let service = CString::new(service.0.as_str()).map_err(|_| invalid())?;
        let expected = encode(&Value::Dictionary(expected.clone())).map_err(|_| invalid())?;
        let replacement = encode(&Value::Dictionary(replacement.clone())).map_err(|_| invalid())?;
        let mut activation_pending = false;
        let code = unsafe {
            flc_mac_replace_network_config(
                service.as_ptr(),
                protocol_id(protocol),
                expected.as_ptr(),
                expected.len(),
                replacement.as_ptr(),
                replacement.len(),
                &mut activation_pending,
            )
        };
        if activation_pending {
            return Err(WriteError::ActivationPending(native_error(code, field)));
        }
        match code {
            OK => Ok(Update::Applied),
            CONFLICT => Ok(Update::Conflict),
            MISSING => Ok(Update::Missing),
            _ => Err(WriteError::Unchanged(native_error(code, field))),
        }
    }
}

fn protocol_id(protocol: Protocol) -> i32 {
    match protocol {
        Protocol::Proxies => 0,
        Protocol::Dns => 1,
    }
}

fn decode(data: CFDataRef, field: &str) -> Result<Value, AppError> {
    if data.is_null() {
        return Err(native_error(INVALID, field));
    }
    // The bridge returns a retained CFData for each successful read.
    let data = OwnedData(data);
    let (buffer, length) = unsafe { (CFDataGetBytePtr(data.0), CFDataGetLength(data.0)) };
    if buffer.is_null() || length <= 0 {
        return Err(native_error(INVALID, field));
    }
    let bytes = unsafe { slice::from_raw_parts(buffer, length as usize) };
    Value::from_reader(Cursor::new(bytes)).map_err(|_| native_error(INVALID, field))
}

struct OwnedData(CFDataRef);

impl Drop for OwnedData {
    fn drop(&mut self) {
        unsafe { CFRelease(self.0.cast()) };
    }
}

pub(super) fn encode(value: &Value) -> Result<Vec<u8>, plist::Error> {
    let mut bytes = Vec::new();
    value.to_writer_binary(&mut bytes)?;
    Ok(bytes)
}
