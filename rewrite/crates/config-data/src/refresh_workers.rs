use crate::profiles::storage_error;
use flclash_contracts::model::AppError;
use std::{
    fs::{self, File, TryLockError},
    io::ErrorKind,
    path::{Path, PathBuf},
};
use tempfile::{Builder, NamedTempFile};

const PREFIX: &str = "refresh-";
const TOKEN_LENGTH: usize = 24;

pub(crate) struct RefreshWorkers(PathBuf);

pub(crate) struct RefreshWorker {
    _lock: NamedTempFile,
    name: String,
}

impl RefreshWorkers {
    pub fn for_database(database: &Path) -> Result<Self, AppError> {
        let path = fs::canonicalize(database).map_err(|_| storage_error())?;
        let mut directory = path.into_os_string();
        directory.push(".refresh");
        Ok(Self(directory.into()))
    }

    pub fn start(&self) -> Result<RefreshWorker, AppError> {
        fs::create_dir_all(&self.0).map_err(|_| storage_error())?;
        let lock = Builder::new()
            .prefix(PREFIX)
            .rand_bytes(TOKEN_LENGTH)
            .tempfile_in(&self.0)
            .map_err(|_| storage_error())?;
        lock.as_file().try_lock().map_err(|_| storage_error())?;
        let name = lock
            .path()
            .file_name()
            .and_then(|name| name.to_str())
            .ok_or_else(storage_error)?
            .to_owned();
        Ok(RefreshWorker { _lock: lock, name })
    }

    pub fn is_live(&self, name: Option<&str>) -> Result<bool, AppError> {
        let Some(name) = name else {
            return Ok(false);
        };
        if !name.strip_prefix(PREFIX).is_some_and(|token| {
            token.len() == TOKEN_LENGTH && token.bytes().all(|byte| byte.is_ascii_alphanumeric())
        }) {
            return Err(storage_error());
        }
        let path = self.0.join(name);
        let file = match File::options().read(true).write(true).open(&path) {
            Ok(file) => file,
            Err(error) if error.kind() == ErrorKind::NotFound => return Ok(false),
            Err(_) => return Err(storage_error()),
        };
        match file.try_lock() {
            Err(TryLockError::WouldBlock) => Ok(true),
            Err(TryLockError::Error(_)) => Err(storage_error()),
            Ok(()) => {
                drop(file);
                let _ = fs::remove_file(path);
                Ok(false)
            }
        }
    }
}

impl RefreshWorker {
    pub fn name(&self) -> &str {
        &self.name
    }
}
