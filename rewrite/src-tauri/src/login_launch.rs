use flclash_contracts::{
    config::LoginLaunchStatus,
    model::{AppError, ErrorCode},
};

#[cfg(any(target_os = "linux", test))]
mod linux;

pub(crate) fn status() -> Option<LoginLaunchStatus> {
    match change_or_read(None) {
        Ok(status) => Some(status),
        Err(error) if error.code == ErrorCode::UnsupportedConfig => None,
        Err(error) => Some(LoginLaunchStatus::Unavailable { error }),
    }
}

pub(crate) fn set_enabled(enabled: bool) -> Result<LoginLaunchStatus, AppError> {
    change_or_read(Some(enabled))
}

#[cfg(windows)]
fn change_or_read(enabled: Option<bool>) -> Result<LoginLaunchStatus, AppError> {
    use flclash_platform_windows::WindowsLoginItem;
    let registered = match enabled {
        Some(enabled) => WindowsLoginItem::set_enabled(enabled)?,
        None => WindowsLoginItem::status()?,
    };
    Ok(if registered {
        LoginLaunchStatus::Registered {}
    } else {
        LoginLaunchStatus::Disabled {}
    })
}

#[cfg(target_os = "macos")]
fn change_or_read(enabled: Option<bool>) -> Result<LoginLaunchStatus, AppError> {
    use flclash_platform_macos::launch::{MacLoginItem, RegistrationStatus};
    let status = match enabled {
        Some(enabled) => MacLoginItem::set_enabled(enabled)?,
        None => MacLoginItem::status()?,
    };
    match (enabled, status) {
        (_, RegistrationStatus::NotFound) => Err(AppError::new(ErrorCode::UnsupportedConfig)),
        (None | Some(false), RegistrationStatus::NotRegistered) => Ok(LoginLaunchStatus::Disabled {}),
        (None | Some(true), RegistrationStatus::Enabled) => Ok(LoginLaunchStatus::Registered {}),
        (None | Some(true), RegistrationStatus::RequiresApproval) => Ok(LoginLaunchStatus::RequiresApproval {}),
        _ => Err(AppError::new(ErrorCode::PermissionDenied)),
    }
}

#[cfg(target_os = "linux")]
fn change_or_read(enabled: Option<bool>) -> Result<LoginLaunchStatus, AppError> {
    let entry = linux::user_entry()?;
    let registered = match enabled {
        Some(enabled) => entry.set_enabled(enabled)?,
        None => entry.enabled()?,
    };
    Ok(if registered {
        LoginLaunchStatus::Registered {}
    } else {
        LoginLaunchStatus::Disabled {}
    })
}

#[cfg(not(any(windows, target_os = "macos", target_os = "linux")))]
fn change_or_read(_: Option<bool>) -> Result<LoginLaunchStatus, AppError> {
    Err(AppError::new(ErrorCode::UnsupportedConfig))
}

#[cfg(test)]
mod tests {
    use super::linux::{LinuxLoginEntry, launcher_path};
    use std::{fs, path::Path};

    #[test]
    fn linux_login_entry_preserves_other_apps_and_honors_desktop_disable() {
        let config = tempfile::tempdir().unwrap();
        let launcher = "/opt/FlClash $20%/FlClashX.AppImage";
        let entry = LinuxLoginEntry::new(config.path(), launcher).unwrap();
        let directory = config.path().join("autostart");
        let path = directory.join("com.follow.clash.rewrite.desktop");
        assert!(!entry.enabled().unwrap());
        assert!(!entry.set_enabled(false).unwrap());
        assert!(!directory.exists());

        assert!(entry.set_enabled(true).unwrap());
        let contents = fs::read_to_string(&path).unwrap();
        assert!(contents.contains(r#"Exec=/usr/bin/env -- "/opt/FlClash \\$20%%/FlClashX.AppImage""#));
        assert!(entry.enabled().unwrap());

        fs::write(&path, format!("{contents}Hidden=true\n")).unwrap();
        assert!(!entry.enabled().unwrap());
        assert!(entry.set_enabled(true).unwrap());
        assert!(entry.enabled().unwrap());

        let legacy = directory.join("FlClashX.desktop");
        fs::write(&legacy, "[Desktop Entry]\nName=Legacy\n").unwrap();
        assert!(!entry.set_enabled(false).unwrap());
        assert!(!entry.enabled().unwrap());
        assert!(!path.exists());
        assert_eq!(fs::read_to_string(legacy).unwrap(), "[Desktop Entry]\nName=Legacy\n");
    }

    #[test]
    fn linux_appimage_uses_original_launcher_and_rejects_invalid_exec_entries() {
        let appimage = Path::new("/home/测试/FlClashX.AppImage");
        let resolved = launcher_path(Some(appimage.as_os_str()), || {
            panic!("the AppImage mount executable must not be registered")
        })
        .unwrap();
        assert_eq!(resolved, appimage);
        let resolved = launcher_path(Some(Path::new("relative.AppImage").as_os_str()), || {
            Ok("/usr/bin/flclash-tauri".into())
        })
        .unwrap();
        assert_eq!(resolved, Path::new("/usr/bin/flclash-tauri"));
        for launcher in ["relative", "/opt/bad\nExec=/bin/false", "/opt/name=bad"] {
            let result = LinuxLoginEntry::new(Path::new("unused"), launcher);
            assert!(matches!(result, Err(error) if error.code == super::ErrorCode::UnsupportedConfig));
        }
    }
}
