use std::{
    env,
    ffi::OsStr,
    io::{self, Read, Write},
    os::windows::process::CommandExt,
    process::{Child, ChildStdin, Command, Stdio},
    sync::mpsc,
    thread,
    time::Duration,
};

use flclash_contracts::model::SessionId;
use windows_sys::Win32::{
    Foundation::ERROR_ACCESS_DENIED,
    System::Threading::{CREATE_BREAKAWAY_FROM_JOB, CREATE_NO_WINDOW},
};

use super::WinInetProxy;

const RECOVER: &str = "--restore-windows-proxy-on-exit";
const READY: u8 = b'1';

pub(super) struct ProxyRecovery {
    owner: SessionId,
    process: Child,
    _owner_pipe: ChildStdin,
}

impl ProxyRecovery {
    pub(super) fn start(owner: &SessionId) -> io::Result<Self> {
        let mut command = Command::new(env::current_exe()?);
        command
            .arg(RECOVER)
            .arg(owner.0.to_string())
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null());
        let mut process = match command
            .creation_flags(CREATE_NO_WINDOW | CREATE_BREAKAWAY_FROM_JOB)
            .spawn()
        {
            Err(error) if error.raw_os_error() == Some(ERROR_ACCESS_DENIED as i32) => {
                command.creation_flags(CREATE_NO_WINDOW).spawn()?
            }
            result => result?,
        };
        let owner_pipe = process.stdin.take().expect("piped worker stdin");
        let mut output = process.stdout.take().expect("piped worker stdout");
        let (send, receive) = mpsc::sync_channel(1);
        let ready = thread::Builder::new()
            .spawn(move || {
                let mut byte = [0];
                let result = output.read_exact(&mut byte).and_then(|()| {
                    if byte == [READY] {
                        Ok(())
                    } else {
                        Err(io::Error::other("unexpected proxy recovery reply"))
                    }
                });
                let _ = send.send(result);
            })
            .and_then(|_| {
                receive
                    .recv_timeout(Duration::from_secs(3))
                    .map_err(io::Error::other)?
            });
        if let Err(error) = ready {
            let _ = process.kill();
            let _ = process.wait();
            return Err(error);
        }
        Ok(Self {
            owner: owner.clone(),
            process,
            _owner_pipe: owner_pipe,
        })
    }

    pub(super) fn watches(&mut self, owner: &SessionId) -> io::Result<bool> {
        Ok(self.owner == *owner && self.process.try_wait()?.is_none())
    }
}

pub fn proxy_recovery_command() -> Option<io::Result<()>> {
    let mut args = env::args_os().skip(1);
    if args.next().as_deref() != Some(OsStr::new(RECOVER)) {
        return None;
    }
    let owner = args
        .next()
        .and_then(|argument| argument.to_str()?.parse().ok());
    Some(match (owner, args.next()) {
        (Some(owner), None) => wait_and_restore(&SessionId(owner)),
        _ => Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "invalid proxy recovery session",
        )),
    })
}

fn wait_and_restore(owner: &SessionId) -> io::Result<()> {
    let mut ready = io::stdout().lock();
    ready.write_all(&[READY])?;
    ready.flush()?;
    if io::stdin().read(&mut [0])? != 0 {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "unexpected proxy recovery signal",
        ));
    }
    WinInetProxy::open_for_current_user()?
        .restore_if_owned(owner)
        .map_err(|error| {
            io::Error::other(format!("Cannot recover Windows proxy: {:?}", error.code))
        })
}
