use std::{
    ffi::OsStr,
    fs,
    io::{self, Write},
    path::{Path, PathBuf},
};

use flclash_contracts::model::{AppError, ErrorCode};

const DESKTOP_FILE: &str = "com.follow.clash.rewrite.desktop";

pub(super) struct LinuxLoginEntry {
    path: PathBuf,
    exec: String,
    contents: String,
}

#[cfg(target_os = "linux")]
pub(super) fn user_entry() -> Result<LinuxLoginEntry, AppError> {
    use std::env;

    let config = env::var_os("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .filter(|path| path.is_absolute())
        .or_else(|| {
            env::var_os("HOME")
                .map(PathBuf::from)
                .filter(|path| path.is_absolute())
                .map(|home| home.join(".config"))
        })
        .ok_or_else(unsupported)?;
    let appimage = env::var_os("APPIMAGE");
    let executable = launcher_path(appimage.as_deref(), env::current_exe)?;
    LinuxLoginEntry::new(&config, executable.to_str().ok_or_else(unsupported)?)
}

pub(super) fn launcher_path(
    appimage: Option<&OsStr>,
    current_exe: impl FnOnce() -> io::Result<PathBuf>,
) -> Result<PathBuf, AppError> {
    match appimage.filter(|path| path.as_encoded_bytes().starts_with(b"/")) {
        Some(path) => Ok(path.into()),
        None => current_exe().map_err(io_error),
    }
}

impl LinuxLoginEntry {
    pub(super) fn new(config: &Path, executable: &str) -> Result<Self, AppError> {
        if !executable.starts_with('/')
            || executable.contains('=')
            || executable.chars().any(char::is_control)
        {
            return Err(unsupported());
        }

        let mut exec = if executable.contains('%') {
            // GLib checks the first executable token before unescaping literal percent signs.
            String::from("/usr/bin/env -- \"")
        } else {
            String::from("\"")
        };
        for character in executable.chars() {
            match character {
                '\\' => exec.push_str(r"\\\\"),
                '"' | '`' | '$' => {
                    exec.push_str(r"\\");
                    exec.push(character);
                }
                '%' => exec.push_str("%%"),
                _ => exec.push(character),
            }
        }
        exec.push('"');
        let try_exec = executable.replace('\\', r"\\");
        let contents = format!(
            "[Desktop Entry]\nType=Application\nName=FlClashX\nExec={exec}\nTryExec={try_exec}\n",
        );
        Ok(Self {
            path: config.join("autostart").join(DESKTOP_FILE),
            exec,
            contents,
        })
    }

    pub(super) fn enabled(&self) -> Result<bool, AppError> {
        let contents = match fs::read_to_string(&self.path) {
            Ok(contents) => contents,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(false),
            Err(error) => return Err(io_error(error)),
        };
        let fields = contents
            .lines()
            .map(str::trim)
            .skip_while(|line| *line != "[Desktop Entry]")
            .skip(1)
            .take_while(|line| !line.starts_with('['))
            .filter_map(|line| line.split_once('='));
        let mut executable_matches = false;
        for (key, value) in fields {
            match (key.trim_end(), value.trim()) {
                ("Hidden", "true") | ("X-GNOME-Autostart-enabled", "false") => return Ok(false),
                ("Exec", value) => executable_matches = value == self.exec,
                _ => {}
            }
        }
        Ok(executable_matches)
    }

    pub(super) fn set_enabled(&self, enabled: bool) -> Result<bool, AppError> {
        if enabled {
            if !self.enabled()? {
                let parent = self.path.parent().ok_or_else(unsupported)?;
                fs::create_dir_all(parent).map_err(io_error)?;
                let mut entry = tempfile::NamedTempFile::new_in(parent).map_err(io_error)?;
                entry.write_all(self.contents.as_bytes()).map_err(io_error)?;
                entry.persist(&self.path).map_err(|error| io_error(error.error))?;
            }
        } else if let Err(error) = fs::remove_file(&self.path)
            && error.kind() != io::ErrorKind::NotFound
        {
            return Err(io_error(error));
        }
        Ok(enabled)
    }
}

fn unsupported() -> AppError {
    AppError::new(ErrorCode::UnsupportedConfig)
}

fn io_error(error: io::Error) -> AppError {
    let denied = error.kind() == io::ErrorKind::PermissionDenied;
    AppError {
        field: Some("launchAtLogin".into()),
        retryable: !denied,
        ..AppError::new(if denied {
            ErrorCode::PermissionDenied
        } else {
            ErrorCode::NetworkUnavailable
        })
    }
}
