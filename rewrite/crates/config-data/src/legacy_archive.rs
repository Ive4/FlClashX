use std::{
    collections::{BTreeMap, HashMap, HashSet},
    fs::{self, File},
    io::{self, BufReader, Read, Seek, SeekFrom, Write},
    path::{Path, PathBuf},
    sync::Arc,
};

use flclash_contracts::model::AppError;
use tempfile::TempDir;
use xz2::{bufread::XzDecoder, stream::Stream};
use zip::{
    ZipArchive,
    read::{ArchiveOffset, Config},
};

use crate::{profiles::storage_error, sources::invalid};

const XZ_MAGIC: &[u8] = b"\xfd7zXZ\0";
const ZIP_MAGIC: &[u8] = b"PK\x03\x04";
const DATABASE: &str = "database.sqlite";
const CONFIG: &str = "config.json";
const PROFILES: &str = "profiles";
pub(crate) const MAX_EXPANDED: u64 = 128 * 1024 * 1024;
pub(crate) const MAX_ARCHIVE: u64 = MAX_EXPANDED + 1024 * 1024;
const MAX_XZ_MEMORY: u64 = 32 * 1024 * 1024;
pub(crate) const MAX_CONFIG: u64 = 1024 * 1024;
pub(crate) const MAX_ENTRIES: usize = u16::MAX as usize - 1;
const MAX_ENTRY_NAME: usize = 4096;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum LegacyArchiveFormat {
    TarXz,
    Zip,
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct LegacyArchiveOmissions {
    pub scripts: bool,
    pub providers: bool,
    pub secure: bool,
    pub other: bool,
}

pub struct LegacyArchive {
    root: TempDir,
    format: LegacyArchiveFormat,
    omitted: LegacyArchiveOmissions,
    pub(crate) scripts: HashMap<i64, Arc<str>>,
    pub(crate) retained: BTreeMap<String, RetainedFile>,
}

pub(crate) struct RetainedFile {
    pub name: String,
    pub path: PathBuf,
    pub size: u64,
}

impl LegacyArchive {
    pub const MAX_INPUT_BYTES: u64 = MAX_ARCHIVE;

    pub fn read(source: impl Read) -> Result<Self, AppError> {
        Self::read_selected(source, true)
    }

    pub fn read_selected(source: impl Read, include_profiles: bool) -> Result<Self, AppError> {
        Self::read_archive(source, include_profiles, false)
    }

    pub(crate) fn read_for_merge(source: impl Read) -> Result<Self, AppError> {
        Self::read_archive(source, true, true)
    }

    fn read_archive(
        mut source: impl Read,
        include_profiles: bool,
        retain: bool,
    ) -> Result<Self, AppError> {
        let mut magic = [0; 6];
        source.read_exact(&mut magic).map_err(|_| archive_error())?;
        let format = match magic.as_slice() {
            XZ_MAGIC => LegacyArchiveFormat::TarXz,
            prefix if prefix.starts_with(ZIP_MAGIC) => LegacyArchiveFormat::Zip,
            _ => return Err(archive_error()),
        };
        let mut archive = tempfile::tempfile().map_err(|_| storage_error())?;
        archive.write_all(&magic).map_err(|_| storage_error())?;
        bounded_copy(source, &mut archive, MAX_ARCHIVE - magic.len() as u64)?;
        archive.rewind().map_err(|_| storage_error())?;

        let mut builder = tempfile::Builder::new();
        builder.prefix("flclash-legacy-");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            builder.permissions(fs::Permissions::from_mode(0o700));
        }
        let root = builder.tempdir().map_err(|_| storage_error())?;
        if include_profiles && !retain {
            fs::create_dir(root.path().join(PROFILES)).map_err(|_| storage_error())?;
        }
        let mut staged = ArchiveStage {
            root: root.path(),
            include_profiles,
            names: HashSet::new(),
            expanded: 0,
            config: false,
            database: false,
            omitted: LegacyArchiveOmissions::default(),
            scripts: HashMap::new(),
            retained: retain.then(BTreeMap::new),
        };
        match format {
            LegacyArchiveFormat::TarXz => staged.read_tar(expand_xz(archive)?)?,
            LegacyArchiveFormat::Zip => staged.read_zip(archive)?,
        }
        if !staged.config || (include_profiles && !staged.database) {
            return Err(archive_error());
        }
        let omitted = staged.omitted;
        let scripts = staged.scripts;
        let retained = staged.retained.unwrap_or_default();
        Ok(Self {
            root,
            format,
            omitted,
            scripts,
            retained,
        })
    }

    pub fn directory(&self) -> &Path {
        self.root.path()
    }

    pub fn format(&self) -> LegacyArchiveFormat {
        self.format
    }

    pub fn omitted(&self) -> LegacyArchiveOmissions {
        self.omitted
    }
}

struct ArchiveStage<'a> {
    root: &'a Path,
    include_profiles: bool,
    names: HashSet<String>,
    expanded: u64,
    config: bool,
    database: bool,
    omitted: LegacyArchiveOmissions,
    scripts: HashMap<i64, Arc<str>>,
    retained: Option<BTreeMap<String, RetainedFile>>,
}

impl ArchiveStage<'_> {
    fn read_tar(&mut self, mut tar_file: File) -> Result<(), AppError> {
        let mut archive = tar::Archive::new(&mut tar_file);
        let mut long_name: Option<Vec<u8>> = None;
        for entry in archive.entries().map_err(|_| archive_error())?.raw(true) {
            let mut entry = entry.map_err(|_| archive_error())?;
            let name = entry.path_bytes().into_owned();
            let kind = entry.header().entry_type();
            let size = entry.size();
            if kind.is_gnu_longname() {
                if long_name.is_some() || name != b"././@LongLink" || size > MAX_ENTRY_NAME as u64 {
                    return Err(archive_error());
                }
                let mut bytes = Vec::new();
                read_entry(&mut entry, &mut bytes, size)?;
                if bytes.last() == Some(&0) {
                    bytes.pop();
                }
                if bytes.len() <= 100 {
                    return Err(archive_error());
                }
                long_name = Some(bytes);
                continue;
            }
            if !kind.is_file() && !kind.is_dir() {
                return Err(archive_error());
            }
            let name = if let Some(long_name) = long_name.take() {
                if !long_name.starts_with(&name) || name.len() != 100 {
                    return Err(archive_error());
                }
                long_name
            } else {
                name
            };
            self.entry(&name, kind.is_dir(), size, &mut entry)?;
        }
        let mut tar_file = archive.into_inner();
        let length = tar_file.metadata().map_err(|_| storage_error())?.len();
        let end = tar_file.stream_position().map_err(|_| storage_error())?;
        if long_name.is_some() || length < end + 512 || length % 512 != 0 {
            return Err(archive_error());
        }
        zero_padding(&mut tar_file)
    }

    fn read_zip(&mut self, mut file: File) -> Result<(), AppError> {
        let (count, central_start) = zip_directory(&mut file)?;
        let config = Config {
            archive_offset: ArchiveOffset::Known(0),
        };
        let mut archive = ZipArchive::with_config(config, file).map_err(|_| archive_error())?;
        if archive.len() != count || archive.central_directory_start() != central_start {
            return Err(archive_error());
        }
        archive
            .validate_header_consistency()
            .map_err(|_| archive_error())?;
        for index in 0..archive.len() {
            let mut entry = archive.by_index(index).map_err(|_| archive_error())?;
            let name = entry.name_raw().to_vec();
            let attributes = entry.external_attributes();
            let kind = (attributes >> 16) & 0o170000;
            let directory = entry.is_dir();
            let normal_kind = if directory { 0o040000 } else { 0o100000 };
            if entry.is_symlink()
                || attributes & 0x08 != 0
                || (!directory && attributes & 0x10 != 0)
                || (kind != 0 && kind != normal_kind)
            {
                return Err(archive_error());
            }
            self.entry(&name, directory, entry.size(), &mut entry)?;
        }
        Ok(())
    }

    fn entry(
        &mut self,
        name: &[u8],
        directory: bool,
        size: u64,
        reader: &mut impl Read,
    ) -> Result<(), AppError> {
        if self.names.len() == MAX_ENTRIES || size > MAX_EXPANDED - self.expanded {
            return Err(size_error());
        }
        self.expanded += size;
        let name = checked_name(name, directory)?;
        if !self.names.insert(name.to_ascii_lowercase()) {
            return Err(archive_error());
        }
        let target = self.target(name)?;
        if directory {
            return if target.is_none() && size == 0 {
                Ok(())
            } else {
                Err(archive_error())
            };
        }
        if name == CONFIG && size > MAX_CONFIG {
            return Err(size_error());
        }
        if let Some(files) = &mut self.retained {
            let key = name.to_ascii_lowercase();
            if matches!(
                key.as_str(),
                "database.sqlite-wal" | "database.sqlite-shm" | "database.sqlite-journal"
            ) {
                return Err(archive_error());
            }
            let path = self.root.join(files.len().to_string());
            let mut output = File::create_new(&path).map_err(|_| storage_error())?;
            read_entry(reader, &mut output, size)?;
            files.insert(
                key,
                RetainedFile {
                    name: name.into(),
                    path,
                    size,
                },
            );
            self.config |= name == CONFIG;
            self.database |= name == DATABASE;
            return Ok(());
        }
        if let Some(target) = target {
            if self.include_profiles || name == CONFIG {
                let mut output = File::create_new(target).map_err(|_| storage_error())?;
                read_entry(reader, &mut output, size)?;
            } else {
                read_entry(reader, &mut io::sink(), size)?;
            }
            self.config |= name == CONFIG;
            self.database |= name == DATABASE;
        } else if self.include_profiles
            && let Some(id) = numeric_entry(name, "scripts/", ".js")
            && size <= crate::profile_script::MAX_SCRIPT_BYTES as u64
        {
            let mut bytes = Vec::with_capacity(size as usize);
            read_entry(reader, &mut bytes, size)?;
            match String::from_utf8(bytes) {
                Ok(script) if !script.trim().is_empty() => {
                    self.scripts.insert(id, Arc::from(script));
                }
                _ => self.omitted.scripts = true,
            }
        } else {
            read_entry(reader, &mut io::sink(), size)?;
            match name.split('/').next() {
                Some("scripts") => self.omitted.scripts = true,
                Some("providers") => self.omitted.providers = true,
                Some("mitm" | "secure_storage") => self.omitted.secure = true,
                _ => self.omitted.other = true,
            }
        }
        Ok(())
    }

    fn target(&self, name: &str) -> Result<Option<PathBuf>, AppError> {
        match name {
            DATABASE | CONFIG => return Ok(Some(self.root.join(name))),
            "database.sqlite-wal" | "database.sqlite-shm" | "database.sqlite-journal" => {
                return Err(archive_error());
            }
            _ => {}
        }
        Ok(numeric_entry(name, "profiles/", ".yaml")
            .map(|id| self.root.join(PROFILES).join(format!("{id}.yaml"))))
    }
}

fn numeric_entry(name: &str, prefix: &str, extension: &str) -> Option<i64> {
    let id = name.strip_prefix(prefix)?.strip_suffix(extension)?;
    id.parse::<i64>()
        .ok()
        .filter(|value| *value >= 0 && value.to_string() == id)
}

fn checked_name(bytes: &[u8], directory: bool) -> Result<&str, AppError> {
    if bytes.len() > MAX_ENTRY_NAME {
        return Err(size_error());
    }
    let name = std::str::from_utf8(bytes).map_err(|_| archive_error())?;
    let name = if directory {
        name.strip_suffix('/').unwrap_or(name)
    } else {
        name
    };
    if name.contains(['\\', ':'])
        || name.chars().any(char::is_control)
        || name
            .split('/')
            .any(|part| part.is_empty() || part.ends_with(['.', ' ']))
    {
        return Err(archive_error());
    }
    Ok(name)
}

fn expand_xz(file: File) -> Result<File, AppError> {
    let length = file.metadata().map_err(|_| storage_error())?.len();
    let stream = Stream::new_stream_decoder(MAX_XZ_MEMORY, 0).map_err(|_| archive_error())?;
    let mut decoder = XzDecoder::new_stream(BufReader::new(file), stream);
    let mut output = tempfile::tempfile().map_err(|_| storage_error())?;
    bounded_copy(&mut decoder, &mut output, MAX_EXPANDED)?;
    let remaining = length
        .checked_sub(decoder.total_in())
        .ok_or_else(archive_error)?;
    if remaining % 4 != 0 {
        return Err(archive_error());
    }
    zero_padding(&mut decoder.into_inner())?;
    output.rewind().map_err(|_| storage_error())?;
    Ok(output)
}

fn zip_directory(file: &mut File) -> Result<(usize, u64), AppError> {
    // FlClash's exporter writes no ZIP comment. The bounded input fits a ZIP32 directory.
    let mut end = [0; 22];
    let end_offset = file.seek(SeekFrom::End(-22)).map_err(|_| archive_error())?;
    file.read_exact(&mut end).map_err(|_| archive_error())?;
    let count = u16::from_le_bytes([end[10], end[11]]) as usize;
    let size = u32::from_le_bytes([end[12], end[13], end[14], end[15]]) as u64;
    let start = u32::from_le_bytes([end[16], end[17], end[18], end[19]]) as u64;
    if count > MAX_ENTRIES {
        return Err(size_error());
    }
    if end[..10] != [b'P', b'K', 5, 6, 0, 0, 0, 0, end[10], end[11]]
        || end[20..] != [0, 0]
        || start + size != end_offset
        || size < count as u64 * 46
    {
        return Err(archive_error());
    }
    Ok((count, start))
}

fn zero_padding(reader: &mut impl Read) -> Result<(), AppError> {
    let mut buffer = [0; 8192];
    loop {
        let count = reader.read(&mut buffer).map_err(|_| archive_error())?;
        if count == 0 {
            return Ok(());
        }
        if buffer[..count].iter().any(|&byte| byte != 0) {
            return Err(archive_error());
        }
    }
}

fn bounded_copy(reader: impl Read, output: &mut impl Write, max: u64) -> Result<u64, AppError> {
    let bytes = io::copy(&mut reader.take(max + 1), output).map_err(|_| archive_error())?;
    if bytes > max {
        return Err(size_error());
    }
    Ok(bytes)
}

fn read_entry(reader: &mut impl Read, output: &mut impl Write, size: u64) -> Result<(), AppError> {
    if bounded_copy(reader, output, size)? != size {
        return Err(archive_error());
    }
    Ok(())
}

fn archive_error() -> AppError {
    invalid("legacyArchive")
}

fn size_error() -> AppError {
    invalid("legacyArchiveSize")
}
