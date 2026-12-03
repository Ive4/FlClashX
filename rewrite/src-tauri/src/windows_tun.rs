#![allow(unsafe_code)]

use std::{
    ffi::OsStr,
    io,
    mem::size_of,
    num::NonZeroU32,
    os::windows::{
        ffi::OsStrExt,
        io::{AsRawHandle, BorrowedHandle, FromRawHandle, OwnedHandle},
    },
    path::Path,
    ptr::null,
};

use flclash_contracts::model::SessionId;
use flclash_desktop_host::ProcessHandle;
use flclash_platform_windows::TunRegistration;
use tokio::sync::{Mutex, watch};
use uuid::Uuid;
use windows_sys::Win32::{
    Foundation::{
        ERROR_CANCELLED, ERROR_NO_DATA, ERROR_PIPE_NOT_CONNECTED, WAIT_OBJECT_0, WAIT_TIMEOUT,
    },
    System::{
        Com::{COINIT_APARTMENTTHREADED, COINIT_DISABLE_OLE1DDE, CoInitializeEx, CoUninitialize},
        Pipes::DisconnectNamedPipe,
        Threading::{GetExitCodeProcess, GetProcessId, WaitForSingleObject},
    },
    UI::{
        Shell::{SEE_MASK_NOASYNC, SEE_MASK_NOCLOSEPROCESS, SHELLEXECUTEINFOW, ShellExecuteExW},
        WindowsAndMessaging::SW_HIDE,
    },
};

static ELEVATION: Mutex<()> = Mutex::const_new(());

pub(crate) async fn install_helper(registration: TunRegistration) -> io::Result<()> {
    let consent = ELEVATION.lock().await;
    tokio::task::spawn_blocking(move || {
        let _consent = consent;
        let (process, _) = elevate(&registration.helper_path(), registration.arguments())?;
        let handle = process.as_raw_handle();
        match unsafe { WaitForSingleObject(handle, 30_000) } {
            WAIT_OBJECT_0 => {
                let mut code = 0;
                if unsafe { GetExitCodeProcess(handle, &raw mut code) } == 0 {
                    return Err(io::Error::last_os_error());
                }
                if code != 0 {
                    return Err(io::Error::other("Windows TUN Helper rejected registration"));
                }
                Ok(())
            }
            WAIT_TIMEOUT => Err(io::ErrorKind::TimedOut.into()),
            _ => Err(io::Error::last_os_error()),
        }
    })
    .await
    .map_err(io::Error::other)?
}

pub(crate) struct TunChild {
    process: OwnedHandle,
    pid: NonZeroU32,
    pipe: Option<OwnedHandle>,
    closing: watch::Sender<bool>,
}

impl TunChild {
    pub(crate) async fn spawn(
        executable: &Path,
        address: &str,
        session: &SessionId,
        server: &impl AsRawHandle,
    ) -> io::Result<(Self, watch::Receiver<bool>)> {
        let pipe_id = address
            .strip_prefix(r"\\.\pipe\FlClashCore_")
            .and_then(|id| Uuid::parse_str(id).ok())
            .ok_or(io::ErrorKind::InvalidInput)?;
        let parameters = format!(
            r"\\.\pipe\FlClashCore_{pipe_id} --ephemeral-rewrite --windows-tun-session {} --windows-tun-host-pid {}",
            session.0,
            std::process::id()
        );
        // The server stays borrowed until its independent handle is duplicated.
        let pipe =
            unsafe { BorrowedHandle::borrow_raw(server.as_raw_handle()) }.try_clone_to_owned()?;
        let executable = executable.to_owned();
        let consent = ELEVATION.lock().await;
        let (closing, cancelled) = watch::channel(false);
        // Returning the owned child keeps cleanup attached to the non-cancellable elevation call.
        let child = tokio::task::spawn_blocking(move || {
            let _consent = consent;
            let (process, pid) = elevate(&executable, &parameters)?;
            Ok::<_, io::Error>(Self {
                process,
                pid,
                pipe: Some(pipe),
                closing,
            })
        })
        .await
        .map_err(io::Error::other)??;
        Ok((child, cancelled))
    }

    pub(crate) fn process_id(&self) -> NonZeroU32 {
        self.pid
    }
}

fn wide(value: impl AsRef<OsStr>) -> Vec<u16> {
    value.as_ref().encode_wide().chain(Some(0)).collect()
}

struct Apartment;

impl Drop for Apartment {
    fn drop(&mut self) {
        unsafe { CoUninitialize() };
    }
}

fn elevate(executable: &Path, parameters: &str) -> io::Result<(OwnedHandle, NonZeroU32)> {
    let directory = executable.parent().ok_or(io::ErrorKind::InvalidInput)?;
    let flags = (COINIT_APARTMENTTHREADED | COINIT_DISABLE_OLE1DDE) as u32;
    let com = unsafe { CoInitializeEx(null(), flags) };
    if com < 0 {
        return Err(io::Error::from_raw_os_error(com));
    }
    let _apartment = Apartment;
    let (verb, executable, parameters, directory) = (
        wide("runas"),
        wide(executable),
        wide(parameters),
        wide(directory),
    );
    let mut request = SHELLEXECUTEINFOW {
        cbSize: size_of::<SHELLEXECUTEINFOW>() as u32,
        fMask: SEE_MASK_NOCLOSEPROCESS | SEE_MASK_NOASYNC,
        lpVerb: verb.as_ptr(),
        lpFile: executable.as_ptr(),
        lpParameters: parameters.as_ptr(),
        lpDirectory: directory.as_ptr(),
        nShow: SW_HIDE,
        ..Default::default()
    };
    if unsafe { ShellExecuteExW(&mut request) } == 0 {
        let error = io::Error::last_os_error();
        if error.raw_os_error() == Some(ERROR_CANCELLED as i32) {
            return Err(io::Error::new(io::ErrorKind::PermissionDenied, error));
        }
        return Err(error);
    }
    if request.hProcess.is_null() {
        return Err(io::Error::other(
            "Windows did not return the launched Core's process handle",
        ));
    }
    let process = unsafe { OwnedHandle::from_raw_handle(request.hProcess) };
    let pid = NonZeroU32::new(unsafe { GetProcessId(process.as_raw_handle()) })
        .ok_or_else(io::Error::last_os_error)?;
    Ok((process, pid))
}

impl ProcessHandle for TunChild {
    fn pid(&self) -> u32 {
        self.pid.get()
    }

    fn try_exited(&mut self) -> io::Result<bool> {
        match unsafe { WaitForSingleObject(self.process.as_raw_handle(), 0) } {
            WAIT_OBJECT_0 => Ok(true),
            WAIT_TIMEOUT => Ok(false),
            _ => Err(io::Error::last_os_error()),
        }
    }

    fn terminate(&mut self) -> io::Result<()> {
        self.closing.send_replace(true);
        if let Some(pipe) = self.pipe.take()
            && unsafe { DisconnectNamedPipe(pipe.as_raw_handle()) } == 0
        {
            let error = io::Error::last_os_error();
            if !matches!(error.raw_os_error(), Some(code) if code == ERROR_PIPE_NOT_CONNECTED as i32 || code == ERROR_NO_DATA as i32)
            {
                return Err(error);
            }
        }
        Ok(())
    }
}

impl Drop for TunChild {
    fn drop(&mut self) {
        let _ = self.terminate();
    }
}
