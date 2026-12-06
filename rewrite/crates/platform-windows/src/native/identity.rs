use std::{
    ffi::OsStr,
    fs::{File, OpenOptions},
    io::{self, Seek, SeekFrom},
    mem::size_of,
    os::windows::{
        fs::{MetadataExt, OpenOptionsExt},
        io::{AsRawHandle, FromRawHandle, OwnedHandle},
    },
    path::{Path, PathBuf},
    ptr::null_mut,
};

use flclash_contracts::model::{AppError, ErrorCode};
use windows_sys::Win32::{
    Foundation::{
        ERROR_INVALID_PARAMETER, ERROR_NO_MORE_FILES, FILETIME, GENERIC_ALL, GENERIC_WRITE, HANDLE,
        INVALID_HANDLE_VALUE, LocalFree, WAIT_OBJECT_0, WAIT_TIMEOUT,
    },
    Security::{
        ACCESS_ALLOWED_ACE, ACE_HEADER,
        Authorization::{
            ConvertSidToStringSidW, ConvertStringSidToSidW, EXPLICIT_ACCESS_W, GRANT_ACCESS,
            GetSecurityInfo, SE_FILE_OBJECT, SE_KERNEL_OBJECT, SetEntriesInAclW, SetSecurityInfo,
            TRUSTEE_IS_SID, TRUSTEE_IS_USER, TRUSTEE_W,
        },
        DACL_SECURITY_INFORMATION, GetAce, GetTokenInformation, INHERIT_ONLY_ACE, IsWellKnownSid,
        OWNER_SECURITY_INFORMATION, PSID, RevertToSelf, TOKEN_ELEVATION, TOKEN_QUERY, TOKEN_USER,
        TokenElevation, TokenUser, WinBuiltinAdministratorsSid, WinLocalSystemSid,
        WinTrust::{
            WINTRUST_ACTION_GENERIC_VERIFY_V2, WINTRUST_DATA, WINTRUST_DATA_0, WINTRUST_FILE_INFO,
            WTD_CACHE_ONLY_URL_RETRIEVAL, WTD_CHOICE_FILE, WTD_REVOCATION_CHECK_CHAIN_EXCLUDE_ROOT,
            WTD_UI_NONE, WinVerifyTrust,
        },
    },
    Storage::FileSystem::{
        DELETE, FILE_APPEND_DATA, FILE_ATTRIBUTE_REPARSE_POINT, FILE_DELETE_CHILD,
        FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OPEN_REPARSE_POINT, FILE_READ_ATTRIBUTES,
        FILE_SHARE_READ, FILE_SHARE_WRITE, FILE_WRITE_ATTRIBUTES, FILE_WRITE_DATA, FILE_WRITE_EA,
        READ_CONTROL, SYNCHRONIZE, WRITE_DAC, WRITE_OWNER,
    },
    System::{
        Com::CoTaskMemFree,
        Diagnostics::ToolHelp::{
            CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW,
            TH32CS_SNAPPROCESS,
        },
        Pipes::{GetNamedPipeClientProcessId, ImpersonateNamedPipeClient},
        SystemServices::{ACCESS_ALLOWED_ACE_TYPE, ACCESS_DENIED_ACE_TYPE},
        Threading::{
            GetCurrentProcess, GetCurrentThread, GetProcessTimes, OpenProcess, OpenProcessToken,
            OpenThreadToken, PROCESS_QUERY_LIMITED_INFORMATION, QueryFullProcessImageNameW,
            WaitForSingleObject,
        },
    },
    UI::Shell::{FOLDERID_ProgramFiles, SHGetKnownFolderPath},
};

use crate::{
    issue,
    trust::{Sha256Pin, check_owner, signature_error},
};

use super::{last_error_if_zero, status, wide, wide_string};

pub(crate) const HELPER_EXE: &str = "flclash-helper.exe";
const HOST_EXE: &str = "flclash-tauri.exe";
const CORE_EXE: &str = "FlClashCore.exe";
const TUN_DRIVER: &str = "wintun.dll";
pub(crate) const INSTALLER_PAYLOAD: [&str; 4] = [HELPER_EXE, HOST_EXE, CORE_EXE, TUN_DRIVER];

struct LocalAllocation(*mut std::ffi::c_void);

impl Drop for LocalAllocation {
    fn drop(&mut self) {
        unsafe { LocalFree(self.0) };
    }
}

pub(crate) struct Process {
    handle: OwnedHandle,
    pub pid: u32,
    pub born: u64,
}

impl Process {
    pub(crate) fn open(pid: u32) -> io::Result<Self> {
        let process = Self::open_with_access(pid, PROCESS_QUERY_LIMITED_INFORMATION | SYNCHRONIZE)?;
        if process.exited()? {
            return Err(io::ErrorKind::NotFound.into());
        }
        Ok(process)
    }

    pub(crate) fn inspect(pid: u32) -> io::Result<Self> {
        Self::open_with_access(pid, PROCESS_QUERY_LIMITED_INFORMATION)
    }

    fn open_with_access(pid: u32, access: u32) -> io::Result<Self> {
        if pid == 0 {
            return Err(io::ErrorKind::InvalidInput.into());
        }
        let raw = unsafe { OpenProcess(access, 0, pid) };
        let handle = own_handle(raw)?;
        let [mut created, mut exited, mut kernel, mut user] = [FILETIME::default(); 4];
        last_error_if_zero(unsafe {
            GetProcessTimes(raw, &mut created, &mut exited, &mut kernel, &mut user)
        })?;
        let born = (u64::from(created.dwHighDateTime) << 32) | u64::from(created.dwLowDateTime);
        Ok(Self { handle, pid, born })
    }

    pub(crate) fn exited(&self) -> io::Result<bool> {
        match unsafe { WaitForSingleObject(self.handle.as_raw_handle(), 0) } {
            WAIT_OBJECT_0 => Ok(true),
            WAIT_TIMEOUT => Ok(false),
            _ => Err(io::Error::last_os_error()),
        }
    }

    pub(crate) fn user(&self) -> io::Result<String> {
        let mut token = null_mut();
        last_error_if_zero(unsafe {
            OpenProcessToken(self.handle.as_raw_handle(), TOKEN_QUERY, &mut token)
        })?;
        token_user(own_handle(token)?)
    }

    pub(crate) fn elevated(&self) -> io::Result<bool> {
        let mut token = null_mut();
        last_error_if_zero(unsafe {
            OpenProcessToken(self.handle.as_raw_handle(), TOKEN_QUERY, &mut token)
        })?;
        let token = own_handle(token)?;
        let mut elevation = TOKEN_ELEVATION::default();
        let mut returned = 0;
        last_error_if_zero(unsafe {
            GetTokenInformation(
                token.as_raw_handle(),
                TokenElevation,
                (&raw mut elevation).cast(),
                size_of::<TOKEN_ELEVATION>() as u32,
                &mut returned,
            )
        })?;
        Ok(elevation.TokenIsElevated != 0)
    }

    fn image(&self) -> io::Result<PathBuf> {
        use std::os::windows::ffi::OsStringExt;

        let mut image = vec![0u16; 32768];
        let mut length = image.len() as u32;
        last_error_if_zero(unsafe {
            QueryFullProcessImageNameW(
                self.handle.as_raw_handle(),
                0,
                image.as_mut_ptr(),
                &mut length,
            )
        })?;
        Ok(std::ffi::OsString::from_wide(&image[..length as usize]).into())
    }
}

pub(crate) fn allow_owner_process_inspection(owner: &str) -> io::Result<()> {
    let owner = wide(owner);
    let mut owner_sid = null_mut();
    last_error_if_zero(unsafe { ConvertStringSidToSidW(owner.as_ptr(), &mut owner_sid) })?;
    let _sid_allocation = LocalAllocation(owner_sid);
    let process = unsafe { GetCurrentProcess() };
    let mut current_acl = null_mut();
    let mut descriptor = null_mut();
    let result = unsafe {
        GetSecurityInfo(
            process,
            SE_KERNEL_OBJECT,
            DACL_SECURITY_INFORMATION,
            null_mut(),
            null_mut(),
            &mut current_acl,
            null_mut(),
            &mut descriptor,
        )
    };
    let _descriptor_allocation = LocalAllocation(descriptor);
    status(result)?;
    if current_acl.is_null() {
        return Err(io::ErrorKind::PermissionDenied.into());
    }
    let access = EXPLICIT_ACCESS_W {
        grfAccessPermissions: PROCESS_QUERY_LIMITED_INFORMATION,
        grfAccessMode: GRANT_ACCESS,
        grfInheritance: 0,
        Trustee: TRUSTEE_W {
            TrusteeForm: TRUSTEE_IS_SID,
            TrusteeType: TRUSTEE_IS_USER,
            ptstrName: owner_sid.cast(),
            ..Default::default()
        },
    };
    let mut updated_acl = null_mut();
    let result = unsafe { SetEntriesInAclW(1, &access, current_acl, &mut updated_acl) };
    let _acl_allocation = LocalAllocation(updated_acl.cast());
    status(result)?;
    if updated_acl.is_null() {
        return Err(io::ErrorKind::PermissionDenied.into());
    }
    status(unsafe {
        SetSecurityInfo(
            process,
            SE_KERNEL_OBJECT,
            DACL_SECURITY_INFORMATION,
            null_mut(),
            null_mut(),
            updated_acl,
            null_mut(),
        )
    })
}

fn own_handle(raw: HANDLE) -> io::Result<OwnedHandle> {
    if raw.is_null() || raw == INVALID_HANDLE_VALUE {
        Err(io::Error::last_os_error())
    } else {
        Ok(unsafe { OwnedHandle::from_raw_handle(raw) })
    }
}

fn sid_text(sid: PSID) -> io::Result<String> {
    let mut text = null_mut();
    last_error_if_zero(unsafe { ConvertSidToStringSidW(sid, &mut text) })?;
    let _allocation = LocalAllocation(text.cast());
    unsafe { wide_string(text) }
}

fn token_user(token: OwnedHandle) -> io::Result<String> {
    let mut length = 0;
    let mut buffer = [0usize; 32];
    last_error_if_zero(unsafe {
        GetTokenInformation(
            token.as_raw_handle(),
            TokenUser,
            buffer.as_mut_ptr().cast(),
            size_of::<[usize; 32]>() as u32,
            &mut length,
        )
    })?;
    // The aligned token buffer owns both TOKEN_USER and the SID it points to.
    sid_text(unsafe { (*buffer.as_ptr().cast::<TOKEN_USER>()).User.Sid })
}

fn impersonated_user(pipe: HANDLE) -> io::Result<String> {
    last_error_if_zero(unsafe { ImpersonateNamedPipeClient(pipe) })?;
    let mut token = null_mut();
    let opened = last_error_if_zero(unsafe {
        OpenThreadToken(GetCurrentThread(), TOKEN_QUERY, 1, &mut token)
    });
    // Continuing on a service thread after failing to revert would retain client credentials.
    if unsafe { RevertToSelf() } == 0 {
        std::process::abort();
    }
    opened?;
    token_user(own_handle(token)?)
}

pub(crate) struct PackageRoot {
    pub directory: PathBuf,
    _directory_handle: File,
}

impl PackageRoot {
    pub(crate) fn open() -> io::Result<Self> {
        let directory = known_folder(&FOLDERID_ProgramFiles)?.join("FlClashX");
        let handle = open_protected_directory(&directory)?;
        Ok(Self {
            directory,
            _directory_handle: handle,
        })
    }

    pub(crate) fn helper_path(&self) -> PathBuf {
        self.directory.join(HELPER_EXE)
    }

    pub(crate) fn check_app_stopped(&self) -> Result<(), AppError> {
        let unavailable = |_| crate::unavailable("installer");
        if installed_app_running(&self.directory).map_err(unavailable)? {
            return Err(issue(
                ErrorCode::VersionConflict,
                "installerAppRunning",
                true,
            ));
        }
        Ok(())
    }

    pub(crate) fn check_running_helper(&self) -> Result<(), AppError> {
        let path = std::env::current_exe().map_err(|_| signature_error())?;
        if same_path(&path, &self.helper_path()) {
            Ok(())
        } else {
            Err(signature_error())
        }
    }
}

fn installed_app_running(directory: &Path) -> io::Result<bool> {
    let snapshot = own_handle(unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) })?;
    let mut entry = PROCESSENTRY32W {
        dwSize: size_of::<PROCESSENTRY32W>() as u32,
        ..Default::default()
    };
    let mut next = unsafe { Process32FirstW(snapshot.as_raw_handle(), &mut entry) };
    while next != 0 {
        let length = entry
            .szExeFile
            .iter()
            .position(|&unit| unit == 0)
            .unwrap_or(entry.szExeFile.len());
        let name = String::from_utf16_lossy(&entry.szExeFile[..length]);
        if [HOST_EXE, CORE_EXE]
            .iter()
            .any(|candidate| name.eq_ignore_ascii_case(candidate))
        {
            match Process::open(entry.th32ProcessID).and_then(|process| process.image()) {
                Ok(path) if same_path(&path, &directory.join(&name)) => return Ok(true),
                Ok(_) => {}
                Err(error)
                    if error.kind() == io::ErrorKind::NotFound
                        || error.raw_os_error() == Some(ERROR_INVALID_PARAMETER as i32) => {}
                Err(error) => return Err(error),
            }
        }
        next = unsafe { Process32NextW(snapshot.as_raw_handle(), &mut entry) };
    }
    let error = io::Error::last_os_error();
    if error.raw_os_error() == Some(ERROR_NO_MORE_FILES as i32) {
        Ok(false)
    } else {
        Err(error)
    }
}

pub(crate) fn known_folder(folder: &windows_sys::core::GUID) -> io::Result<PathBuf> {
    let mut path = null_mut();
    let result = unsafe { SHGetKnownFolderPath(folder, 0, null_mut(), &mut path) };
    let directory = if result >= 0 && !path.is_null() {
        unsafe { wide_string(path) }.map(PathBuf::from)
    } else {
        Err(io::Error::other("cannot locate Windows known folder"))
    };
    unsafe { CoTaskMemFree(path.cast()) };
    directory
}

pub(crate) fn same_path(first: &Path, second: &Path) -> bool {
    let [Some(first), Some(second)] = [first.to_str(), second.to_str()] else {
        return false;
    };
    let first = first.strip_prefix(r"\\?\").unwrap_or(first);
    let second = second.strip_prefix(r"\\?\").unwrap_or(second);
    first.eq_ignore_ascii_case(second)
}

const TRUSTED_INSTALLER: &str = "S-1-5-80-956008885-3418522649-1831038044-1853292631-2271478464";

fn system_trustee(sid: PSID) -> bool {
    !sid.is_null()
        && (unsafe {
            IsWellKnownSid(sid, WinLocalSystemSid) != 0
                || IsWellKnownSid(sid, WinBuiltinAdministratorsSid) != 0
        } || sid_text(sid).is_ok_and(|value| value == TRUSTED_INSTALLER))
}

fn check_protected(file: &File) -> io::Result<()> {
    if file.metadata()?.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
        return Err(io::ErrorKind::PermissionDenied.into());
    }
    let mut owner = null_mut();
    let mut acl = null_mut();
    let mut descriptor = null_mut();
    let result = unsafe {
        GetSecurityInfo(
            file.as_raw_handle(),
            SE_FILE_OBJECT,
            OWNER_SECURITY_INFORMATION | DACL_SECURITY_INFORMATION,
            &mut owner,
            null_mut(),
            &mut acl,
            null_mut(),
            &mut descriptor,
        )
    };
    let _allocation = LocalAllocation(descriptor);
    status(result)?;
    if !system_trustee(owner) || acl.is_null() {
        return Err(io::ErrorKind::PermissionDenied.into());
    }

    const WRITE_ACCESS: u32 = GENERIC_ALL
        | GENERIC_WRITE
        | WRITE_DAC
        | WRITE_OWNER
        | DELETE
        | FILE_WRITE_DATA
        | FILE_APPEND_DATA
        | FILE_WRITE_EA
        | FILE_WRITE_ATTRIBUTES
        | FILE_DELETE_CHILD;
    // The ACL and its ACE pointers remain live until the security descriptor is freed.
    for index in 0..u32::from(unsafe { (*acl).AceCount }) {
        let mut pointer = null_mut();
        last_error_if_zero(unsafe { GetAce(acl, index, &mut pointer) })?;
        let header = unsafe { &*pointer.cast::<ACE_HEADER>() };
        if u32::from(header.AceFlags) & INHERIT_ONLY_ACE != 0 {
            continue;
        }
        match u32::from(header.AceType) {
            ACCESS_ALLOWED_ACE_TYPE => {
                let ace = unsafe { &*pointer.cast::<ACCESS_ALLOWED_ACE>() };
                if ace.Mask & WRITE_ACCESS != 0
                    && !system_trustee((&raw const ace.SidStart).cast_mut().cast())
                {
                    return Err(io::ErrorKind::PermissionDenied.into());
                }
            }
            ACCESS_DENIED_ACE_TYPE => {}
            _ => return Err(io::ErrorKind::PermissionDenied.into()),
        }
    }
    Ok(())
}

pub(crate) fn open_protected_directory(path: &Path) -> io::Result<File> {
    let handle = OpenOptions::new()
        .access_mode(READ_CONTROL | FILE_READ_ATTRIBUTES)
        .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE)
        .custom_flags(FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT)
        .open(path)?;
    if !handle.metadata()?.is_dir() {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    check_protected(&handle)?;
    Ok(handle)
}

pub(crate) fn open_protected_file(path: &Path) -> io::Result<File> {
    let file = OpenOptions::new()
        .read(true)
        .share_mode(FILE_SHARE_READ)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
        .open(path)?;
    check_protected(&file)?;
    if !file.metadata()?.is_file() {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    Ok(file)
}

pub(crate) fn verify_installer_payload(
    directory: &Path,
    pins: [&str; 4],
    require_signatures: bool,
) -> Result<(), AppError> {
    for (index, (name, pin)) in INSTALLER_PAYLOAD.into_iter().zip(pins).enumerate() {
        let path = directory.join(name);
        if require_signatures && index < 3 {
            VerifiedImage::open(path, Some(pin))?;
        } else {
            let file = open_protected_file(&path).map_err(|_| signature_error())?;
            Sha256Pin::parse(pin)?.verify(file)?;
        }
    }
    Ok(())
}

pub fn lock_verified_tun_installer(path: &Path, sha256: &str) -> Result<File, AppError> {
    let file = OpenOptions::new()
        .read(true)
        .share_mode(FILE_SHARE_READ)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
        .open(path)
        .map_err(|_| signature_error())?;
    let metadata = file.metadata().map_err(|_| signature_error())?;
    if !metadata.is_file() || metadata.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
        return Err(signature_error());
    }
    Sha256Pin::parse(sha256)?.verify(&file)?;
    authenticode(path, &file)?;
    Ok(file)
}

#[cfg(test)]
#[test]
fn a_matching_download_hash_still_requires_an_authenticode_signature() {
    let staging = tempfile::tempdir().unwrap();
    let path = staging.path().join("setup.exe");
    let bytes = b"unsigned download";
    std::fs::write(&path, bytes).unwrap();
    let digest = Sha256Pin::encode_reader(bytes.as_slice()).unwrap();
    let error = lock_verified_tun_installer(&path, &digest).unwrap_err();
    assert_eq!(error.code, ErrorCode::SignatureInvalid);
}

struct VerifiedImage {
    path: PathBuf,
    file: File,
    last_write: u64,
}

impl VerifiedImage {
    fn rewind(&self) -> Result<&File, AppError> {
        let mut file = &self.file;
        file.seek(SeekFrom::Start(0))
            .map_err(|_| signature_error())?;
        Ok(file)
    }

    fn open(path: PathBuf, pin: Option<&str>) -> Result<Self, AppError> {
        let file = open_protected_file(&path).map_err(|_| signature_error())?;
        let metadata = file.metadata().map_err(|_| signature_error())?;
        if let Some(pin) = pin {
            Sha256Pin::parse(pin)?.verify(&file)?;
        }
        authenticode(&path, &file)?;
        let last_write = metadata.last_write_time();
        Ok(Self {
            path,
            file,
            last_write,
        })
    }

    fn check(&self, process: &Process) -> Result<(), AppError> {
        let path = process.image().map_err(|_| signature_error())?;
        if same_path(&path, &self.path) && process.born >= self.last_write {
            Ok(())
        } else {
            Err(signature_error())
        }
    }
}

fn authenticode(path: &Path, file: &File) -> Result<(), AppError> {
    let path = wide(path);
    let mut subject = WINTRUST_FILE_INFO {
        cbStruct: size_of::<WINTRUST_FILE_INFO>() as u32,
        pcwszFilePath: path.as_ptr(),
        hFile: file.as_raw_handle(),
        pgKnownSubject: null_mut(),
    };
    let mut action = WINTRUST_ACTION_GENERIC_VERIFY_V2;
    let mut data = WINTRUST_DATA {
        cbStruct: size_of::<WINTRUST_DATA>() as u32,
        dwUIChoice: WTD_UI_NONE,
        dwUnionChoice: WTD_CHOICE_FILE,
        Anonymous: WINTRUST_DATA_0 {
            pFile: &mut subject,
        },
        dwProvFlags: WTD_CACHE_ONLY_URL_RETRIEVAL | WTD_REVOCATION_CHECK_CHAIN_EXCLUDE_ROOT,
        ..Default::default()
    };
    if unsafe { WinVerifyTrust(INVALID_HANDLE_VALUE, &mut action, (&raw mut data).cast()) } == 0 {
        Ok(())
    } else {
        Err(signature_error())
    }
}

pub(crate) struct Bundle {
    pub root: PackageRoot,
    helper: VerifiedImage,
    host: VerifiedImage,
    core: VerifiedImage,
}

impl Bundle {
    pub(crate) fn open(pins: &[String; 3]) -> Result<Self, AppError> {
        let root = PackageRoot::open().map_err(|_| signature_error())?;
        root.check_running_helper()?;
        let bundle = Self::from_root(root, pins.each_ref().map(|pin| Some(pin.as_str())))?;
        bundle.verify_helper(&Process::open(std::process::id()).map_err(|_| signature_error())?)?;
        Ok(bundle)
    }

    pub(crate) fn open_for_host(core: &Path) -> Result<Self, AppError> {
        let root = PackageRoot::open().map_err(|_| signature_error())?;
        if !same_path(core, &root.directory.join(CORE_EXE)) {
            return Err(signature_error());
        }
        let bundle = Self::open_tun_root(root)?;
        bundle.verify_host(&Process::open(std::process::id()).map_err(|_| signature_error())?)?;
        Ok(bundle)
    }

    pub(crate) fn open_installed_tun() -> Result<Self, AppError> {
        Self::open_tun_root(PackageRoot::open().map_err(|_| signature_error())?)
    }

    fn open_tun_root(root: PackageRoot) -> Result<Self, AppError> {
        open_protected_file(&root.directory.join(TUN_DRIVER)).map_err(|_| signature_error())?;
        Self::from_root(root, [None; 3])
    }

    pub(crate) fn from_root(root: PackageRoot, pins: [Option<&str>; 3]) -> Result<Self, AppError> {
        let helper = VerifiedImage::open(root.helper_path(), pins[0])?;
        let host = VerifiedImage::open(root.directory.join(HOST_EXE), pins[1])?;
        let core = VerifiedImage::open(root.directory.join(CORE_EXE), pins[2])?;
        Ok(Self {
            root,
            helper,
            host,
            core,
        })
    }

    pub(crate) fn verify_pins(&self, pins: [&OsStr; 3]) -> Result<(), AppError> {
        for (image, pin) in [&self.helper, &self.host, &self.core].into_iter().zip(pins) {
            let pin = pin.to_str().ok_or_else(signature_error)?;
            Sha256Pin::parse(pin)?.verify(image.rewind()?)?;
        }
        Ok(())
    }

    pub(crate) fn pins(&self) -> Result<[String; 3], AppError> {
        Ok([
            Sha256Pin::encode_reader(self.helper.rewind()?)?,
            Sha256Pin::encode_reader(self.host.rewind()?)?,
            Sha256Pin::encode_reader(self.core.rewind()?)?,
        ])
    }

    pub(crate) fn verify_helper(&self, process: &Process) -> Result<(), AppError> {
        self.helper.check(process)
    }

    pub(crate) fn verify_host(&self, process: &Process) -> Result<(), AppError> {
        self.host.check(process)
    }

    pub(crate) fn verified_core(&self, pid: u32, owner: &str) -> Result<Process, AppError> {
        let process =
            Process::open(pid).map_err(|_| issue(ErrorCode::StaleSession, "tun", false))?;
        let sid = process.user().map_err(|_| denied())?;
        check_owner(owner, &sid)?;
        self.core.check(&process)?;
        Ok(process)
    }

    pub(crate) fn verified_peer(&self, pipe: HANDLE, owner: &str) -> Result<Process, AppError> {
        let process = verified_pipe_process(pipe, owner)?;
        self.verify_host(&process)?;
        Ok(process)
    }
}

pub(crate) fn verified_pipe_process(pipe: HANDLE, owner: &str) -> Result<Process, AppError> {
    check_owner(owner, &impersonated_user(pipe).map_err(|_| denied())?)?;
    let mut pid = 0;
    last_error_if_zero(unsafe { GetNamedPipeClientProcessId(pipe, &mut pid) })
        .map_err(|_| denied())?;
    let process = Process::open(pid).map_err(|_| denied())?;
    check_owner(owner, &process.user().map_err(|_| denied())?)?;
    Ok(process)
}

fn denied() -> AppError {
    issue(ErrorCode::PermissionDenied, "helper", false)
}
