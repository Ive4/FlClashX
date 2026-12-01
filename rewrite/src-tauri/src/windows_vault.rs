use std::{
    io,
    marker::PhantomData,
    mem::{size_of, size_of_val},
    os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle},
    ptr::null_mut,
    rc::Rc,
};

use windows_sys::Win32::{
    Foundation::{HANDLE, LocalFree, WAIT_ABANDONED, WAIT_FAILED, WAIT_OBJECT_0, WAIT_TIMEOUT},
    Security::{
        Authorization::{
            ConvertSidToStringSidW, ConvertStringSecurityDescriptorToSecurityDescriptorW,
            SDDL_REVISION_1,
        },
        GetTokenInformation, SECURITY_ATTRIBUTES, TOKEN_USER, TokenUser,
    },
    Storage::FileSystem::SYNCHRONIZE,
    System::Threading::{CreateMutexExW, MUTEX_MODIFY_STATE, ReleaseMutex, WaitForSingleObject},
};

const VAULT_WAIT_MS: u32 = 2_000;
const ACCESS: u32 = SYNCHRONIZE | MUTEX_MODIFY_STATE;
const EFFECTIVE_THREAD_TOKEN: HANDLE = -6_isize as HANDLE;

struct VaultGuard {
    handle: OwnedHandle,
    _thread: PhantomData<Rc<()>>,
}

impl Drop for VaultGuard {
    fn drop(&mut self) {
        unsafe { ReleaseMutex(self.handle.as_raw_handle()) };
    }
}

pub fn lock_windows_profile_vault() -> io::Result<impl Drop> {
    lock_scope("profiles", VAULT_WAIT_MS)
}

fn lock_scope(scope: &str, timeout_ms: u32) -> io::Result<VaultGuard> {
    let sid = effective_user_sid()?;
    let name = wide(&format!(
        r"Global\FlClashX.Rewrite.ProfileVault.v1.{scope}.{sid}"
    ));
    let sddl = wide(&format!("D:P(A;;0x{ACCESS:x};;;{sid})"));
    let mut descriptor = null_mut();
    if unsafe {
        ConvertStringSecurityDescriptorToSecurityDescriptorW(
            sddl.as_ptr(),
            SDDL_REVISION_1,
            &mut descriptor,
            null_mut(),
        )
    } == 0
    {
        return Err(io::Error::last_os_error());
    }
    let attributes = SECURITY_ATTRIBUTES {
        nLength: size_of::<SECURITY_ATTRIBUTES>() as u32,
        lpSecurityDescriptor: descriptor,
        bInheritHandle: 0,
    };
    let handle = unsafe { CreateMutexExW(&attributes, name.as_ptr(), 0, ACCESS) };
    let error = handle.is_null().then(io::Error::last_os_error);
    unsafe { LocalFree(descriptor) };
    if let Some(error) = error {
        return Err(error);
    }

    let handle = unsafe { OwnedHandle::from_raw_handle(handle) };
    match unsafe { WaitForSingleObject(handle.as_raw_handle(), timeout_ms) } {
        WAIT_OBJECT_0 => Ok(VaultGuard {
            handle,
            _thread: PhantomData,
        }),
        WAIT_TIMEOUT => Err(io::ErrorKind::TimedOut.into()),
        WAIT_ABANDONED => {
            unsafe { ReleaseMutex(handle.as_raw_handle()) };
            Err(io::Error::other("Profile vault lock was abandoned"))
        }
        WAIT_FAILED => Err(io::Error::last_os_error()),
        _ => Err(io::Error::other("Unexpected profile vault wait result")),
    }
}

fn effective_user_sid() -> io::Result<String> {
    // GetCurrentThreadEffectiveToken is an inline pseudo-handle in the Windows SDK.
    let mut buffer = [0usize; 32];
    let mut bytes = 0;
    if unsafe {
        GetTokenInformation(
            EFFECTIVE_THREAD_TOKEN,
            TokenUser,
            buffer.as_mut_ptr().cast(),
            size_of_val(&buffer) as u32,
            &mut bytes,
        )
    } == 0
    {
        return Err(io::Error::last_os_error());
    }
    let sid = unsafe { (*buffer.as_ptr().cast::<TOKEN_USER>()).User.Sid };
    let mut text = null_mut();
    if unsafe { ConvertSidToStringSidW(sid, &mut text) } == 0 {
        return Err(io::Error::last_os_error());
    }
    let mut len = 0;
    while unsafe { *text.add(len) } != 0 {
        len += 1;
    }
    let sid = String::from_utf16_lossy(unsafe { std::slice::from_raw_parts(text, len) });
    unsafe { LocalFree(text.cast()) };
    Ok(sid)
}

fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain(Some(0)).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        env, fs,
        path::PathBuf,
        process::{Command, Stdio},
        thread,
        time::{Duration, Instant},
    };

    #[test]
    fn vault_lock_excludes_another_process_until_released() {
        const SCOPE: &str = "FLCLASH_VAULT_TEST_SCOPE";
        const BLOCKED: &str = "FLCLASH_VAULT_TEST_BLOCKED";
        if let Some(scope) = env::var_os(SCOPE) {
            let scope = scope.to_str().unwrap();
            assert!(
                matches!(lock_scope(scope, 100), Err(error) if error.kind() == io::ErrorKind::TimedOut)
            );
            fs::write(PathBuf::from(env::var_os(BLOCKED).unwrap()), []).unwrap();
            let _guard = lock_scope(scope, 4000).unwrap();
            return;
        }

        let dir = tempfile::tempdir().unwrap();
        let blocked = dir.path().join("blocked");
        let scope = format!("test-{}", uuid::Uuid::new_v4());
        let guard = lock_scope(&scope, 2000).unwrap();
        let mut child = Command::new(env::current_exe().unwrap())
            .args([
                "--exact",
                "windows_vault::tests::vault_lock_excludes_another_process_until_released",
            ])
            .env(SCOPE, &scope)
            .env(BLOCKED, &blocked)
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        let deadline = Instant::now() + Duration::from_secs(5);
        while !blocked.is_file() && Instant::now() < deadline && child.try_wait().unwrap().is_none()
        {
            thread::sleep(Duration::from_millis(5));
        }
        let was_blocked = blocked.is_file();
        drop(guard);
        let output = child.wait_with_output().unwrap();
        assert!(
            was_blocked && output.status.success(),
            "child did not wait for the parent to release the mutex: {} {}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
    }
}
