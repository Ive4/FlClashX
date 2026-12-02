#![deny(unsafe_code)]

mod commands;
mod composition;
mod diagnostics;
mod editor;
mod legacy_restore;
mod profile_io;
mod profile_preview;
mod runtime_events;
mod sidecar;
mod subscription_proxy;
mod subscription_scheduler;
#[cfg(windows)]
#[allow(unsafe_code)]
mod windows_vault;
#[cfg(windows)]
mod windows_tun;

pub use commands::{
    AppCommandService, ViewerReadiness, app_command_handlers, register_app_commands,
    with_editor_pages,
};
pub use composition::{
    CompleteConnectionShortcut, ConnectionShortcut, DesktopService, HomeAdmission, LockedHome,
};
pub use editor::EditorNavigation;
pub use profile_io::ProfileDialogs;
pub use runtime_events::{consume_runtime_events, forward_runtime_events};
#[cfg(windows)]
#[doc(hidden)]
pub use windows_vault::lock_windows_profile_vault;
