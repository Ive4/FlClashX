use crate::{issue, system_state::Target, unavailable};
use flclash_contracts::model::{AppError, ErrorCode};
use plist::Dictionary;
use serde::{Deserialize, Serialize};
use std::{
    fs::{self, File, OpenOptions},
    io::ErrorKind,
    path::PathBuf,
    sync::atomic::{AtomicU64, Ordering},
};

const FIELD: &str = "takeoverJournal";
const VERSION: u32 = 1;
static NEXT_TEMP: AtomicU64 = AtomicU64::new(0);

#[derive(Deserialize, Serialize)]
pub(crate) struct SavedSettings {
    pub(crate) target: Target,
    pub(crate) original: Dictionary,
    pub(crate) installed: Dictionary,
}

#[derive(Deserialize, Serialize)]
struct Snapshot {
    version: u32,
    settings: Vec<SavedSettings>,
}

pub(crate) struct Journal(PathBuf);

impl Journal {
    pub(crate) fn open(path: PathBuf) -> Result<(Self, Vec<SavedSettings>), AppError> {
        if !path.is_absolute() || path.file_name().is_none() {
            return Err(issue(ErrorCode::ValidationFailed, FIELD, false));
        }
        let settings = match File::open(&path) {
            Ok(file) => {
                let snapshot: Snapshot = plist::from_reader(file)
                    .map_err(|_| issue(ErrorCode::ValidationFailed, FIELD, false))?;
                if snapshot.version != VERSION {
                    return Err(issue(ErrorCode::VersionConflict, FIELD, false));
                }
                snapshot.settings
            }
            Err(error) if error.kind() == ErrorKind::NotFound => Vec::new(),
            Err(_) => return Err(unavailable(FIELD)),
        };
        Ok((Self(path), settings))
    }

    pub(crate) fn save(&self, settings: Vec<SavedSettings>) -> Result<(), AppError> {
        let mut options = OpenOptions::new();
        options.create_new(true).write(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }

        let id = NEXT_TEMP.fetch_add(1, Ordering::Relaxed);
        let temporary = self
            .0
            .with_extension(format!("{}-{id}.tmp", std::process::id()));
        let mut file = options.open(&temporary).map_err(|_| unavailable(FIELD))?;
        let snapshot = Snapshot {
            version: VERSION,
            settings,
        };
        let written =
            plist::to_writer_binary(&mut file, &snapshot).is_ok() && file.sync_all().is_ok();
        drop(file);
        if written && fs::rename(&temporary, &self.0).is_ok() {
            Ok(())
        } else {
            let _ = fs::remove_file(&temporary);
            Err(unavailable(FIELD))
        }
    }
}
