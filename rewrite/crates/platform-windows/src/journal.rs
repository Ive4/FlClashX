use std::{
    fs::{self, File, OpenOptions},
    io::{self, Read, Write},
    path::{Path, PathBuf},
};

use serde::{Serialize, de::DeserializeOwned};

const MAX_JOURNAL: usize = 64 * 1024;

pub(crate) struct Journal {
    path: PathBuf,
    _lock: File,
}

impl Journal {
    pub(crate) fn open(directory: &Path, name: &str) -> io::Result<Self> {
        fs::create_dir_all(directory)?;
        let path = directory.join(name);
        let lock = OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(path.with_extension("lock"))?;
        lock.try_lock()?;
        Ok(Self { path, _lock: lock })
    }

    pub(crate) fn read<T: DeserializeOwned>(&self) -> io::Result<Option<T>> {
        let file = match File::open(&self.path) {
            Ok(file) => file,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(error) => return Err(error),
        };
        let mut bytes = Vec::new();
        file.take(MAX_JOURNAL as u64 + 1).read_to_end(&mut bytes)?;
        if bytes.len() > MAX_JOURNAL {
            return Err(io::Error::other("takeover journal exceeds its size limit"));
        }
        serde_json::from_slice(&bytes)
            .map(Some)
            .map_err(io::Error::other)
    }

    pub(crate) fn write<T: Serialize>(&self, change: &T) -> io::Result<()> {
        let bytes = serde_json::to_vec(change).map_err(io::Error::other)?;
        if bytes.len() > MAX_JOURNAL {
            return Err(io::Error::other("takeover journal exceeds its size limit"));
        }
        let staging = self.path.with_extension("tmp");
        let mut file = File::create(&staging)?;
        file.write_all(&bytes)?;
        file.sync_all()?;
        drop(file);
        fs::rename(staging, &self.path)
    }

    pub(crate) fn clear(&self) -> io::Result<()> {
        match fs::remove_file(&self.path) {
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
            result => result,
        }
    }
}
