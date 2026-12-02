use std::{ffi::OsString, io, os::windows::ffi::OsStrExt};

use flclash_contracts::model::{AppError, ErrorCode};
use winreg::{
    RegKey,
    enums::{HKEY_CURRENT_USER, KEY_QUERY_VALUE, KEY_SET_VALUE},
};

const RUN_KEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";
const VALUE_NAME: &str = "FlClashX.Rewrite";

pub struct WindowsLoginItem;

impl WindowsLoginItem {
    pub fn status() -> Result<bool, AppError> {
        let command = login_command()?;
        let run = RegKey::predef(HKEY_CURRENT_USER).open_subkey_with_flags(RUN_KEY, KEY_QUERY_VALUE);
        match run {
            Ok(run) => registered(&run, &command).map_err(registration_error),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(false),
            Err(error) => Err(registration_error(error)),
        }
    }

    pub fn set_enabled(enabled: bool) -> Result<bool, AppError> {
        let command = login_command()?;
        let user = RegKey::predef(HKEY_CURRENT_USER);
        let access = KEY_QUERY_VALUE | KEY_SET_VALUE;
        if enabled {
            let (run, _) = user
                .create_subkey_with_flags(RUN_KEY, access)
                .map_err(registration_error)?;
            if !registered(&run, &command).map_err(registration_error)? {
                run.set_value(VALUE_NAME, &command).map_err(registration_error)?;
            }
        } else {
            let run = match user.open_subkey_with_flags(RUN_KEY, access) {
                Ok(run) => run,
                Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(false),
                Err(error) => return Err(registration_error(error)),
            };
            if registered(&run, &command).map_err(registration_error)?
                && let Err(error) = run.delete_value(VALUE_NAME)
                && error.kind() != io::ErrorKind::NotFound
            {
                return Err(registration_error(error));
            }
        }
        Ok(enabled)
    }
}

fn login_command() -> Result<OsString, AppError> {
    let executable = std::env::current_exe().map_err(registration_error)?;
    let mut command = OsString::from("\"");
    command.push(executable);
    command.push("\"");
    if command.encode_wide().count() > 260 {
        return Err(crate::issue(ErrorCode::UnsupportedConfig, "launchAtLogin", false));
    }
    Ok(command)
}

fn registered(run: &RegKey, command: &OsString) -> io::Result<bool> {
    match run.get_value::<OsString, _>(VALUE_NAME) {
        Ok(existing) => Ok(existing == *command),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(false),
        Err(error) => Err(error),
    }
}

fn registration_error(error: io::Error) -> AppError {
    if error.kind() == io::ErrorKind::PermissionDenied {
        crate::issue(ErrorCode::PermissionDenied, "launchAtLogin", false)
    } else {
        crate::unavailable("launchAtLogin")
    }
}
