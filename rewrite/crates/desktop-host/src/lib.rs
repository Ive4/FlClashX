#![forbid(unsafe_code)]

mod boot;
pub mod ipc;
#[cfg(any(
    test,
    all(feature = "native-controls", any(target_os = "macos", windows))
))]
pub mod native_controls;
mod process;
mod replay;
mod session;
mod tray;
mod window;

pub use boot::{BootConfig, PermissionPort};
pub use process::{CommandLauncher, LeaseIdentity, ProcessHandle, ProcessLauncher, ProcessTiming};
pub use replay::RequestFence;
pub use session::{
    AppliedProfileSource, DesktopHost, HostIntent, HostReceipt, HostStateEvent, HostSubscription,
    LiveCore, StoppedProfileApply,
};
pub use tray::{BackgroundHost, TrayAction};
pub use window::{
    AttachRequest, AttachedSession, AttachmentCredential, BackgroundStatus, DetachDisposition,
    DetachReceipt, WindowToken,
};
