use std::{
    io,
    mem::size_of,
    os::windows::io::AsRawHandle,
    ptr::{null, null_mut},
};

use flclash_contracts::model::{AppError, ErrorCode};
use tokio::net::windows::named_pipe::{NamedPipeClient, NamedPipeServer, ServerOptions};
use windows_sys::Win32::{
    Foundation::{INVALID_HANDLE_VALUE, LocalFree},
    Security::{
        Authorization::{ConvertStringSecurityDescriptorToSecurityDescriptorW, SDDL_REVISION_1},
        SECURITY_ATTRIBUTES,
    },
    Storage::FileSystem::{
        CreateFileW, FILE_FLAG_OVERLAPPED, FILE_READ_ATTRIBUTES, FILE_READ_DATA, FILE_WRITE_DATA,
        OPEN_EXISTING, SECURITY_IDENTIFICATION, SECURITY_SQOS_PRESENT, SYNCHRONIZE,
    },
    System::Pipes::GetNamedPipeServerProcessId,
};

use crate::issue;

use super::{last_error_if_zero, wide};

const NAME: &str = r"\\.\pipe\FlClashX.Takeover.v1";

const CLIENT_ACCESS: u32 = FILE_READ_DATA | FILE_WRITE_DATA | FILE_READ_ATTRIBUTES | SYNCHRONIZE;

pub(crate) fn server(owner: &str, first_instance: bool) -> io::Result<NamedPipeServer> {
    server_at(NAME, owner, first_instance)
}

fn server_at(name: &str, owner: &str, first_instance: bool) -> io::Result<NamedPipeServer> {
    if !owner.starts_with("S-1-")
        || owner.len() > 184
        || !owner[2..]
            .bytes()
            .all(|byte| byte.is_ascii_digit() || byte == b'-')
    {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    // Generic write would also grant the account permission to create pipe instances.
    let sddl = wide(format!("D:P(A;;GA;;;SY)(A;;0x{CLIENT_ACCESS:x};;;{owner})"));
    let mut descriptor = null_mut();
    last_error_if_zero(unsafe {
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
            .first_pipe_instance(first_instance)
            .reject_remote_clients(true)
            .create_with_security_attributes_raw(name, (&raw mut attributes).cast())
    };
    unsafe { LocalFree(descriptor) };
    pipe
}

pub(crate) fn client() -> io::Result<NamedPipeClient> {
    client_at(NAME)
}

fn client_at(name: &str) -> io::Result<NamedPipeClient> {
    let name = wide(name);
    let raw = unsafe {
        CreateFileW(
            name.as_ptr(),
            CLIENT_ACCESS,
            0,
            null(),
            OPEN_EXISTING,
            FILE_FLAG_OVERLAPPED | SECURITY_SQOS_PRESENT | SECURITY_IDENTIFICATION,
            null_mut(),
        )
    };
    if raw == INVALID_HANDLE_VALUE {
        return Err(io::Error::last_os_error());
    }
    unsafe { NamedPipeClient::from_raw_handle(raw) }
}

pub(crate) fn check_server(pipe: &NamedPipeClient, scm_pid: u32) -> Result<(), AppError> {
    let mut actual_pid = 0;
    let found = unsafe { GetNamedPipeServerProcessId(pipe.as_raw_handle(), &mut actual_pid) };
    if found != 0 && actual_pid != 0 && actual_pid == scm_pid {
        Ok(())
    } else {
        Err(issue(ErrorCode::PermissionDenied, "helper", false))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::native::identity::{Process, verified_pipe_process};
    use tokio::{
        io::{AsyncReadExt, AsyncWriteExt},
        time::timeout,
    };

    #[tokio::test]
    async fn local_pipe_checks_kernel_sids_and_pids() {
        timeout(crate::ipc::DEADLINE, async {
            let pid = std::process::id();
            let user = Process::open(pid).unwrap().user().unwrap();
            let name = format!(r"\\.\pipe\FlClashX.W11.Test.{}", uuid::Uuid::new_v4());
            let mut server = server_at(&name, &user, true).unwrap();
            let mut client = client_at(&name).unwrap();
            check_server(&client, pid).unwrap();
            assert_eq!(
                check_server(&client, 0).unwrap_err().code,
                ErrorCode::PermissionDenied
            );
            server.connect().await.unwrap();
            client.write_u8(1).await.unwrap();
            assert_eq!(server.read_u8().await.unwrap(), 1);
            let actual = verified_pipe_process(server.as_raw_handle(), &user).unwrap();
            assert_eq!(actual.pid, pid);
            assert!(matches!(
                verified_pipe_process(server.as_raw_handle(), "S-1-0-0"),
                Err(error) if error.code == ErrorCode::PermissionDenied
            ));
        })
        .await
        .unwrap();
    }
}
