use std::{
    ffi::{OsStr, OsString},
    fs::{self, File},
    io,
    path::Path,
};

use flclash_contracts::model::AppError;
use serde_json::{Value, json};
use windows_service::service::{
    Service, ServiceAccess, ServiceConfig as ScmConfig, ServiceInfo, ServiceState,
};

use super::{
    SERVICE, helper_arguments, installer_root, launch_arguments, maintenance_service,
    quiesce_service, scm_error, start_service,
};
use crate::{
    native::identity::{
        INSTALLER_PAYLOAD, PackageRoot, open_protected_directory, verify_installer_payload,
    },
    trust::signature_error,
    unavailable,
};

struct InstalledHelper {
    service: Service,
    config: ScmConfig,
    arguments: Vec<OsString>,
    was_running: bool,
}

impl InstalledHelper {
    fn inspect(root: &PackageRoot) -> Result<Option<Self>, AppError> {
        let access = ServiceAccess::CHANGE_CONFIG | ServiceAccess::START | ServiceAccess::STOP;
        let Some(service) = maintenance_service(access)? else {
            return Ok(None);
        };
        let config = service.query_config().map_err(scm_error)?;
        let arguments = helper_arguments(&config, root)?;
        let was_running = match service.query_status().map_err(scm_error)?.current_state {
            ServiceState::Running => true,
            ServiceState::Stopped => false,
            _ => return Err(unavailable("installer")),
        };
        Ok(Some(Self {
            service,
            config,
            arguments,
            was_running,
        }))
    }

    fn configure(&self, root: &PackageRoot, arguments: Vec<OsString>) -> Result<(), AppError> {
        self.service
            .change_config(&ServiceInfo {
                name: SERVICE.into(),
                display_name: self.config.display_name.clone(),
                service_type: self.config.service_type,
                start_type: self.config.start_type,
                error_control: self.config.error_control,
                executable_path: root.helper_path(),
                launch_arguments: arguments,
                dependencies: self.config.dependencies.clone(),
                account_name: None,
                account_password: None,
            })
            .map_err(scm_error)
    }
}

#[derive(Default)]
struct PayloadChanges {
    saved: [bool; INSTALLER_PAYLOAD.len()],
    replaced: [bool; INSTALLER_PAYLOAD.len()],
}

impl PayloadChanges {
    fn replace(&mut self, destination: &Path, incoming: &Path, backup: &Path) -> io::Result<()> {
        for (index, name) in INSTALLER_PAYLOAD.into_iter().enumerate() {
            let installed = destination.join(name);
            match fs::symlink_metadata(&installed) {
                Ok(metadata) if metadata.is_file() => {
                    fs::rename(&installed, backup.join(name))?;
                    self.saved[index] = true;
                }
                Ok(_) => return Err(io::ErrorKind::InvalidData.into()),
                Err(error) if error.kind() == io::ErrorKind::NotFound => {}
                Err(error) => return Err(error),
            }
            fs::rename(incoming.join(name), installed)?;
            self.replaced[index] = true;
        }
        Ok(())
    }

    fn restore(&self, destination: &Path, backup: &Path) -> io::Result<()> {
        let mut result = Ok(());
        for (index, name) in INSTALLER_PAYLOAD.into_iter().enumerate().rev() {
            let installed = destination.join(name);
            let restored = if self.saved[index] {
                fs::rename(backup.join(name), installed)
            } else if self.replaced[index] {
                fs::remove_file(installed)
            } else {
                continue;
            };
            result = result.and(restored);
        }
        result
    }
}

pub(super) fn apply(
    directory: &OsStr,
    staged: &Path,
    pins: [&str; 4],
    require_signatures: bool,
) -> Result<Value, AppError> {
    let root = installer_root(directory)?;
    let helper = InstalledHelper::inspect(&root)?;
    let work = tempfile::Builder::new()
        .prefix("FlClashX-Update-")
        .tempdir_in(&root.directory)
        .map_err(|_| unavailable("installer"))?;
    let _work_handle = open_protected_directory(work.path()).map_err(|_| signature_error())?;
    let incoming = work.path().join("incoming");
    let backup = work.path().join("previous");
    let create_directory = |path: &Path| {
        fs::create_dir(path).map_err(|_| unavailable("installer"))?;
        open_protected_directory(path).map_err(|_| signature_error())
    };
    let _incoming_handle = create_directory(&incoming)?;
    let _backup_handle = create_directory(&backup)?;
    for name in INSTALLER_PAYLOAD {
        let mut source = File::open(staged.join(name)).map_err(|_| unavailable("installer"))?;
        let mut target =
            File::create_new(incoming.join(name)).map_err(|_| unavailable("installer"))?;
        io::copy(&mut source, &mut target).map_err(|_| unavailable("installer"))?;
    }
    verify_installer_payload(&incoming, pins, require_signatures || helper.is_some())?;
    root.check_app_stopped()?;

    let mut files = PayloadChanges::default();
    let mut configured = false;
    let mut starting = false;
    let result = (|| {
        if let Some(helper) = &helper {
            quiesce_service(&helper.service, &root)?;
        }
        files
            .replace(&root.directory, &incoming, &backup)
            .map_err(|_| unavailable("installer"))?;
        let Some(helper) = &helper else {
            return Ok(json!({"service": "absent"}));
        };
        let owner = helper.arguments[1].to_str().ok_or_else(signature_error)?;
        let arguments = launch_arguments(owner, [pins[0], pins[1], pins[2]]);
        if arguments != helper.arguments {
            helper.configure(&root, arguments)?;
            configured = true;
        }
        starting = true;
        start_service(&helper.service)
    })();
    let Err(failure) = result else { return result };
    let restored = (|| {
        if let Some(helper) = &helper
            && starting
        {
            quiesce_service(&helper.service, &root)?;
        }
        files
            .restore(&root.directory, &backup)
            .map_err(|_| unavailable("installerRollback"))?;
        if let Some(helper) = &helper {
            if configured {
                helper.configure(&root, helper.arguments.clone())?;
            }
            if helper.was_running {
                start_service(&helper.service)?;
            }
        }
        Ok::<(), AppError>(())
    })();
    if restored.is_err() {
        let work = work.keep();
        eprintln!("FlClashX setup backup location: {}", work.display());
        return Err(unavailable("installerRollback"));
    }
    Err(failure)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn restores_old_payloads_and_removes_new_files_after_a_partial_swap() {
        let directory = tempfile::tempdir().unwrap();
        let live = directory.path().join("live");
        let incoming = directory.path().join("incoming");
        let backup = directory.path().join("backup");
        for path in [&live, &incoming, &backup] {
            fs::create_dir(path).unwrap();
        }
        let [helper, host, core, driver] = INSTALLER_PAYLOAD;
        for name in [helper, core, driver] {
            fs::write(live.join(name), name.as_bytes()).unwrap();
        }
        for name in [helper, host] {
            fs::write(incoming.join(name), b"new").unwrap();
        }

        let mut changes = PayloadChanges::default();
        assert!(changes.replace(&live, &incoming, &backup).is_err());
        assert_eq!(fs::read(live.join(helper)).unwrap(), b"new");
        assert!(live.join(host).is_file());
        assert!(!live.join(core).exists());

        changes.restore(&live, &backup).unwrap();
        assert!(!live.join(host).exists());
        for name in [helper, core, driver] {
            assert_eq!(fs::read(live.join(name)).unwrap(), name.as_bytes());
        }
        assert_eq!(fs::read_dir(&backup).unwrap().count(), 0);
    }
}
