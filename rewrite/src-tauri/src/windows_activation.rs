use std::{
    fs::{File, OpenOptions},
    io::{self, Read, Write},
    os::windows::{
        fs::{MetadataExt, OpenOptionsExt},
        io::{AsRawHandle, FromRawHandle, OwnedHandle},
    },
    path::Path,
    ptr::null_mut,
    time::Duration,
};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::windows::named_pipe::{ClientOptions, NamedPipeServer, ServerOptions},
    sync::oneshot,
    time::{sleep, timeout},
};
use uuid::Uuid;
use windows_sys::Win32::{
    Foundation::{
        ERROR_FILE_NOT_FOUND, ERROR_NO_DATA, ERROR_PIPE_BUSY, ERROR_PIPE_NOT_CONNECTED, LocalFree,
    },
    Security::{
        Authorization::{
            ConvertSidToStringSidW, ConvertStringSecurityDescriptorToSecurityDescriptorW,
            SDDL_REVISION_1,
        },
        GetTokenInformation, SECURITY_ATTRIBUTES, TOKEN_QUERY, TOKEN_USER, TokenUser,
    },
    Storage::FileSystem::{
        BY_HANDLE_FILE_INFORMATION, FILE_ATTRIBUTE_REPARSE_POINT, FILE_FLAG_BACKUP_SEMANTICS,
        FILE_FLAG_DELETE_ON_CLOSE, FILE_FLAG_OPEN_REPARSE_POINT, FILE_SHARE_READ, FILE_TYPE_DISK,
        GetFileInformationByHandle, GetFileType,
    },
    System::{
        Pipes::{
            GetNamedPipeClientSessionId, GetNamedPipeServerProcessId, GetNamedPipeServerSessionId,
        },
        RemoteDesktop::ProcessIdToSessionId,
        Threading::{GetCurrentProcess, OpenProcessToken},
    },
    UI::WindowsAndMessaging::AllowSetForegroundWindow,
};

const ENDPOINT: &str = "host.show";
const DEADLINE: Duration = Duration::from_secs(8);
const SHOW: u8 = b'S';
const SHOWN: u8 = b'Y';

pub(super) struct Listener {
    pipe: NamedPipeServer,
    name: String,
    session: u32,
    _registration: File,
}

fn checked(success: i32) -> io::Result<()> {
    if success == 0 {
        Err(io::Error::last_os_error())
    } else {
        Ok(())
    }
}

fn session_id() -> io::Result<u32> {
    let mut session = 0;
    checked(unsafe { ProcessIdToSessionId(std::process::id(), &mut session) })?;
    Ok(session)
}

fn home_identity(home: &Path) -> io::Result<String> {
    let directory = OpenOptions::new()
        .read(true)
        .custom_flags(FILE_FLAG_BACKUP_SEMANTICS)
        .open(home)?;
    let mut info = BY_HANDLE_FILE_INFORMATION::default();
    checked(unsafe { GetFileInformationByHandle(directory.as_raw_handle(), &mut info) })?;
    Ok(format!(
        "{:08x}{:08x}{:08x}",
        info.dwVolumeSerialNumber, info.nFileIndexHigh, info.nFileIndexLow
    ))
}

fn pipe_name(home: &str, id: Uuid) -> String {
    format!(r"\\.\pipe\FlClashX.Show.v1.{home}.{id}")
}

fn user_pipe(name: &str, first: bool) -> io::Result<NamedPipeServer> {
    let mut token = null_mut();
    checked(unsafe { OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) })?;
    let token = unsafe { OwnedHandle::from_raw_handle(token) };
    let mut buffer = [0usize; 32];
    let mut length = 0;
    checked(unsafe {
        GetTokenInformation(
            token.as_raw_handle(),
            TokenUser,
            buffer.as_mut_ptr().cast(),
            size_of_val(&buffer) as u32,
            &mut length,
        )
    })?;
    let sid = unsafe { (*buffer.as_ptr().cast::<TOKEN_USER>()).User.Sid };
    let mut sid_text = null_mut();
    checked(unsafe { ConvertSidToStringSidW(sid, &mut sid_text) })?;
    let mut length = 0;
    unsafe {
        while *sid_text.add(length) != 0 {
            length += 1;
        }
    }
    let user = String::from_utf16_lossy(unsafe { std::slice::from_raw_parts(sid_text, length) });
    unsafe { LocalFree(sid_text.cast()) };
    let sddl: Vec<u16> = format!("D:P(A;;GA;;;{user})")
        .encode_utf16()
        .chain(Some(0))
        .collect();
    let mut descriptor = null_mut();
    checked(unsafe {
        ConvertStringSecurityDescriptorToSecurityDescriptorW(
            sddl.as_ptr(),
            SDDL_REVISION_1,
            &mut descriptor,
            null_mut(),
        )
    })?;
    let mut attributes = SECURITY_ATTRIBUTES {
        nLength: size_of::<SECURITY_ATTRIBUTES>() as u32,
        lpSecurityDescriptor: descriptor,
        bInheritHandle: 0,
    };
    let pipe = unsafe {
        ServerOptions::new()
            .first_pipe_instance(first)
            .reject_remote_clients(true)
            .create_with_security_attributes_raw(name, (&raw mut attributes).cast())
    };
    unsafe { LocalFree(descriptor) };
    pipe
}

impl Listener {
    pub(super) fn optional(owner: &flclash_tauri::LockedHome) -> Option<Self> {
        Self::bind(owner)
            .map_err(|error| eprintln!("Repeat launch unavailable: {error}"))
            .ok()
    }

    pub(super) fn bind(owner: &flclash_tauri::LockedHome) -> io::Result<Self> {
        let session = session_id()?;
        let id = Uuid::new_v4();
        let name = pipe_name(&home_identity(owner.path())?, id);
        let pipe = user_pipe(&name, true)?;
        let mut registration = OpenOptions::new()
            .write(true)
            .create_new(true)
            .share_mode(FILE_SHARE_READ)
            .custom_flags(FILE_FLAG_DELETE_ON_CLOSE)
            .open(owner.path().join(ENDPOINT))?;
        let mut record = [0u8; 24];
        record[..4].copy_from_slice(&std::process::id().to_le_bytes());
        record[4..8].copy_from_slice(&session.to_le_bytes());
        record[8..].copy_from_slice(id.as_bytes());
        registration.write_all(&record)?;
        Ok(Self {
            pipe,
            name,
            session,
            _registration: registration,
        })
    }

    pub(super) async fn serve(&mut self, show: impl Fn(oneshot::Sender<bool>)) -> io::Result<()> {
        loop {
            let connected = self.pipe.connect().await;
            let next = user_pipe(&self.name, false)?;
            let mut client = std::mem::replace(&mut self.pipe, next);
            match connected {
                Ok(()) => {
                    let _ = timeout(DEADLINE, Self::handle(&mut client, self.session, &show)).await;
                }
                Err(error) if matches!(error.raw_os_error(), Some(code) if code == ERROR_NO_DATA as i32 || code == ERROR_PIPE_NOT_CONNECTED as i32) =>
                    {}
                Err(error) => return Err(error),
            }
        }
    }

    async fn handle(
        pipe: &mut NamedPipeServer,
        session: u32,
        show: &impl Fn(oneshot::Sender<bool>),
    ) -> io::Result<()> {
        let mut peer = 0;
        checked(unsafe { GetNamedPipeClientSessionId(pipe.as_raw_handle(), &mut peer) })?;
        if peer != session || pipe.read_u8().await? != SHOW {
            return Err(io::ErrorKind::PermissionDenied.into());
        }
        let (reply, receipt) = oneshot::channel();
        show(reply);
        pipe.write_u8(if receipt.await.unwrap_or(false) {
            SHOWN
        } else {
            0
        })
        .await?;
        // Keep the connection alive until the client consumes its receipt.
        let _ = pipe.read_u8().await;
        Ok(())
    }
}

pub(super) async fn activate(home: &Path, diagnostic: bool) -> io::Result<()> {
    if diagnostic {
        return Err(io::Error::new(
            io::ErrorKind::AlreadyExists,
            "The data directory is already in use; diagnostic launch requires a stopped host",
        ));
    }
    timeout(DEADLINE, request_show(home)).await.map_err(|_| {
        io::Error::new(
            io::ErrorKind::TimedOut,
            "The existing host did not confirm showing its window",
        )
    })?
}

async fn request_show(home: &Path) -> io::Result<()> {
    let session = session_id()?;
    let identity = home_identity(home)?;
    let (mut pipe, pid) = loop {
        match read_registration(home) {
            Ok(record) => {
                let peer_session = u32::from_le_bytes(record[4..8].try_into().unwrap());
                if peer_session != session {
                    return Err(io::ErrorKind::PermissionDenied.into());
                }
                let pid = u32::from_le_bytes(record[..4].try_into().unwrap());
                let id = Uuid::from_bytes(record[8..].try_into().unwrap());
                match ClientOptions::new().open(pipe_name(&identity, id)) {
                    Ok(pipe) => break (pipe, pid),
                    Err(error) if matches!(error.raw_os_error(), Some(code) if code == ERROR_FILE_NOT_FOUND as i32 || code == ERROR_PIPE_BUSY as i32) =>
                        {}
                    Err(error) => return Err(error),
                }
            }
            Err(error)
                if matches!(
                    error.kind(),
                    io::ErrorKind::NotFound | io::ErrorKind::UnexpectedEof
                ) => {}
            Err(error) => return Err(error),
        }
        sleep(Duration::from_millis(50)).await;
    };
    let mut server_pid = 0;
    let mut server_session = 0;
    checked(unsafe { GetNamedPipeServerProcessId(pipe.as_raw_handle(), &mut server_pid) })?;
    checked(unsafe { GetNamedPipeServerSessionId(pipe.as_raw_handle(), &mut server_session) })?;
    if server_session != session || server_pid != pid {
        return Err(io::ErrorKind::PermissionDenied.into());
    }
    unsafe { AllowSetForegroundWindow(pid) };
    pipe.write_u8(SHOW).await?;
    if pipe.read_u8().await? != SHOWN {
        return Err(io::Error::other("The existing window could not be shown"));
    }
    Ok(())
}

fn read_registration(home: &Path) -> io::Result<[u8; 24]> {
    let mut file = OpenOptions::new()
        .read(true)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT | FILE_FLAG_BACKUP_SEMANTICS)
        .open(home.join(ENDPOINT))?;
    if unsafe { GetFileType(file.as_raw_handle()) } != FILE_TYPE_DISK {
        return Err(io::ErrorKind::InvalidData.into());
    }
    let metadata = file.metadata()?;
    let mut record = [0; 24];
    if !metadata.is_file()
        || metadata.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0
        || metadata.len() > record.len() as u64
    {
        return Err(io::ErrorKind::InvalidData.into());
    }
    file.read_exact(&mut record)?;
    Ok(record)
}

#[cfg(test)]
mod tests {
    use super::*;
    use flclash_tauri::{DesktopService, HomeAdmission, LockedHome};
    use tokio::sync::mpsc;

    #[test]
    fn a_registration_must_be_a_regular_file_and_never_follows_a_link() {
        let home = tempfile::tempdir().unwrap();
        let marker = home.path().join(ENDPOINT);
        std::fs::create_dir(&marker).unwrap();
        assert_eq!(
            read_registration(home.path()).unwrap_err().kind(),
            io::ErrorKind::InvalidData
        );
        std::fs::remove_dir(&marker).unwrap();
        let target = home.path().join("unrelated");
        std::fs::write(&target, [0xAB; 24]).unwrap();
        match std::os::windows::fs::symlink_file(&target, &marker) {
            Ok(()) => {
                assert_eq!(
                    read_registration(home.path()).unwrap_err().kind(),
                    io::ErrorKind::InvalidData
                );
                assert_eq!(std::fs::read(target).unwrap(), [0xAB; 24]);
            }
            Err(error) if error.raw_os_error() == Some(1314) => eprintln!(
                "Creating a symlink requires Windows Developer Mode or SeCreateSymbolicLinkPrivilege"
            ),
            Err(error) => panic!("cannot create marker link: {error}"),
        }
    }

    #[tokio::test(start_paused = true)]
    async fn an_existing_marker_preserves_its_contents_and_never_shows_another_home() {
        let first = tempfile::tempdir().unwrap();
        let second = tempfile::tempdir().unwrap();
        let HomeAdmission::Owned(first_owner) = LockedHome::acquire(first.path()).unwrap() else {
            panic!("first")
        };
        let HomeAdmission::Owned(second_owner) = LockedHome::acquire(second.path()).unwrap() else {
            panic!("second")
        };
        let mut source = Listener::bind(&first_owner).unwrap();
        let (calls, mut unexpected) = mpsc::unbounded_channel();
        let worker = tokio::spawn(async move {
            source
                .serve(|reply| {
                    let _ = calls.send(());
                    let _ = reply.send(true);
                })
                .await
        });
        let marker = std::fs::read(first.path().join(ENDPOINT)).unwrap();
        std::fs::write(second.path().join(ENDPOINT), &marker).unwrap();
        assert!(Listener::optional(&second_owner).is_none());
        let service =
            DesktopService::open_owned(second.path().join("unused-core"), second_owner, false)
                .unwrap();
        assert_eq!(std::fs::read(second.path().join(ENDPOINT)).unwrap(), marker);
        assert_eq!(
            activate(second.path(), false).await.unwrap_err().kind(),
            io::ErrorKind::TimedOut
        );
        assert!(unexpected.try_recv().is_err());
        service.shutdown().await.unwrap();
        worker.abort();
    }

    #[tokio::test(start_paused = true)]
    async fn a_lost_owner_cannot_acknowledge_or_create_a_profile_store() {
        let temp = tempfile::tempdir().unwrap();
        let HomeAdmission::Owned(owner) = LockedHome::acquire(temp.path()).unwrap() else {
            panic!("owner")
        };
        let HomeAdmission::Busy(home) = LockedHome::acquire(temp.path()).unwrap() else {
            panic!("contender")
        };
        drop(owner);
        assert_eq!(
            activate(&home, false).await.unwrap_err().kind(),
            io::ErrorKind::TimedOut
        );
        assert!(!home.join("profiles.sqlite3").exists());
        assert!(matches!(
            LockedHome::acquire(&home).unwrap(),
            HomeAdmission::Owned(_)
        ));
    }

    #[tokio::test]
    async fn only_contending_ordinary_launches_show_the_owner_and_wait_for_its_window() {
        for safe_owner in [false, true] {
            let temp = tempfile::tempdir().unwrap();
            let HomeAdmission::Owned(owner) = LockedHome::acquire(temp.path()).unwrap() else {
                panic!("first owner")
            };
            let HomeAdmission::Busy(path) = LockedHome::acquire(&temp.path().join(".")).unwrap()
            else {
                panic!("same canonical lock")
            };
            let other = tempfile::tempdir().unwrap();
            let HomeAdmission::Owned(other_owner) = LockedHome::acquire(other.path()).unwrap()
            else {
                panic!("independent lock")
            };
            let mut listener = Listener::bind(&owner).unwrap();
            let name = listener.name.clone();
            drop(ClientOptions::new().open(&name).unwrap());
            let service =
                DesktopService::open_owned(temp.path().join("unused-core"), owner, safe_owner)
                    .unwrap();
            let (calls, mut show) = mpsc::unbounded_channel();
            let worker = tokio::spawn(async move {
                listener
                    .serve(|reply| {
                        let _ = calls.send(reply);
                    })
                    .await
            });
            assert_eq!(
                activate(&path, true).await.unwrap_err().kind(),
                io::ErrorKind::AlreadyExists
            );
            assert!(
                timeout(
                    Duration::from_millis(125),
                    activate(other_owner.path(), false)
                )
                .await
                .is_err()
            );
            assert!(show.try_recv().is_err());
            let mut invalid = ClientOptions::new().open(&name).unwrap();
            invalid.write_u8(b'!').await.unwrap();
            assert!(invalid.read_u8().await.is_err());
            assert!(show.try_recv().is_err());
            for accepted in [true, false, true] {
                let path = path.clone();
                let mut second = tokio::spawn(async move { activate(&path, false).await });
                let receipt = tokio::select! {
                    early = &mut second => panic!("launcher returned before Show: {early:?}"),
                    call = timeout(Duration::from_secs(3), show.recv()) => call.unwrap().unwrap(),
                };
                assert!(!second.is_finished());
                receipt.send(accepted).unwrap();
                assert_eq!(second.await.unwrap().is_ok(), accepted);
            }
            worker.abort();
            let _ = worker.await;
            assert!(!path.join(ENDPOINT).exists());
            service.shutdown().await.unwrap();
            drop(service);
            assert!(matches!(
                LockedHome::acquire(&path).unwrap(),
                HomeAdmission::Owned(_)
            ));
        }
    }
}
