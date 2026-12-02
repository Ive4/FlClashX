#![deny(unsafe_code)]

mod commands;
mod composition;
mod diagnostics;
mod editor;
mod legacy_restore;
mod login_launch;
mod profile_io;
mod profile_preview;
#[cfg(windows)]
mod qr_image;
mod runtime_events;
mod sidecar;
mod snippet_backup;
mod snippet_oauth;
mod subscription_proxy;
mod subscription_scheduler;
mod webdav;
#[cfg(windows)]
#[allow(unsafe_code)]
mod windows_clipboard;
#[cfg(windows)]
mod windows_tun;
#[cfg(windows)]
#[allow(unsafe_code)]
mod windows_vault;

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
