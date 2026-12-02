use async_trait::async_trait;
use flclash_contracts::ports::{TakeoverIntent, TakeoverRequirements};
use std::{
    ffi::OsString,
    io,
    path::PathBuf,
    process::{Child, Command, Stdio},
    time::Duration,
};
use tokio::time::{Instant, sleep_until};
use uuid::Uuid;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LeaseIdentity {
    pub instance: Uuid,
    pub pid: u32,
}

#[async_trait]
pub trait ProcessLauncher: Send + Sync {
    /// Dropping the launch future must prevent an unowned child from taking over the network.
    async fn spawn(&self, intent: &TakeoverIntent) -> io::Result<Box<dyn ProcessHandle>>;
}

pub trait ProcessHandle: Send {
    fn pid(&self) -> u32;
    /// Poll without waiting. `true` confirms the owned child has been reaped. An error leaves its status unknown.
    fn try_exited(&mut self) -> io::Result<bool>;
    /// Signal only this child and return promptly. Completion is checked with `try_exited`.
    fn terminate(&mut self) -> io::Result<()>;
}

pub struct CommandLauncher {
    executable: PathBuf,
    args: Vec<OsString>,
}

impl CommandLauncher {
    pub fn new(executable: PathBuf, args: Vec<OsString>) -> io::Result<Self> {
        if !executable.is_absolute() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "expected an absolute executable path",
            ));
        }
        Ok(Self { executable, args })
    }
}

#[async_trait]
impl ProcessLauncher for CommandLauncher {
    async fn spawn(&self, intent: &TakeoverIntent) -> io::Result<Box<dyn ProcessHandle>> {
        if intent.desired.tun {
            return Err(io::Error::from(io::ErrorKind::PermissionDenied));
        }
        let mut command = Command::new(&self.executable);
        command
            .args(&self.args)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            command.creation_flags(0x08000000); // CREATE_NO_WINDOW
        }
        command
            .spawn()
            .map(|child| Box::new(DirectChild(child)) as Box<dyn ProcessHandle>)
    }
}

struct DirectChild(Child);

impl ProcessHandle for DirectChild {
    fn pid(&self) -> u32 {
        self.0.id()
    }

    fn try_exited(&mut self) -> io::Result<bool> {
        self.0.try_wait().map(|status| status.is_some())
    }

    fn terminate(&mut self) -> io::Result<()> {
        self.0.kill()
    }
}

impl Drop for DirectChild {
    fn drop(&mut self) {
        if !matches!(self.0.try_wait(), Ok(Some(_))) {
            let _ = self.0.kill();
        }
    }
}

#[derive(Clone, Copy)]
pub struct ProcessTiming {
    pub poll_interval: Duration,
    pub exit_timeout: Duration,
}

impl Default for ProcessTiming {
    fn default() -> Self {
        Self {
            poll_interval: Duration::from_millis(250),
            exit_timeout: Duration::from_secs(3),
        }
    }
}

pub(crate) struct ProcessLease {
    handle: Box<dyn ProcessHandle>,
    identity: LeaseIdentity,
    requirements: TakeoverRequirements,
    exited: bool,
}

impl ProcessLease {
    pub(crate) async fn spawn(
        launcher: &dyn ProcessLauncher,
        intent: &TakeoverIntent,
    ) -> io::Result<Self> {
        let instance = Uuid::new_v4();
        let handle = launcher.spawn(intent).await?;
        let identity = LeaseIdentity {
            instance,
            pid: handle.pid(),
        };
        Ok(Self {
            handle,
            identity,
            requirements: intent.desired,
            exited: false,
        })
    }

    pub(crate) fn identity(&self) -> &LeaseIdentity {
        &self.identity
    }

    pub(crate) fn requirements(&self) -> TakeoverRequirements {
        self.requirements
    }

    pub(crate) fn poll_exited(&mut self) -> io::Result<bool> {
        if !self.exited {
            self.exited = self.handle.try_exited()?;
        }
        Ok(self.exited)
    }

    pub(crate) fn confirmed_exit(&mut self) -> bool {
        matches!(self.poll_exited(), Ok(true))
    }

    pub(crate) async fn stop(&mut self, timing: ProcessTiming) -> bool {
        if self.confirmed_exit() {
            return true;
        }
        let _ = self.handle.terminate();
        let deadline = Instant::now() + timing.exit_timeout;
        loop {
            if self.confirmed_exit() {
                return true;
            }
            let now = Instant::now();
            if now >= deadline {
                return false;
            }
            sleep_until((now + timing.poll_interval).min(deadline)).await;
        }
    }
}
