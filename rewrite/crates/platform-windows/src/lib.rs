#![deny(unsafe_op_in_unsafe_fn)]

#[cfg(any(windows, test))]
mod ipc;
mod journal;
#[cfg(windows)]
mod native;
mod pac;
#[cfg(windows)]
mod power;
mod reconcile;
#[cfg(windows)]
mod service;
mod system_state;
#[cfg(any(windows, test))]
mod trust;
mod tun;

use flclash_contracts::model::{AppError, ErrorCode};

#[cfg(windows)]
pub use native::dns::session_adapter_id;
#[cfg(windows)]
pub use native::identity::lock_verified_tun_installer;
#[cfg(windows)]
pub use native::login::WindowsLoginItem;
#[cfg(windows)]
pub use native::proxy::{WinInetProxy, proxy_recovery_command};
pub use pac::PacServer;
#[cfg(windows)]
pub use power::PowerNotifications;
pub use reconcile::{WindowsTakeover, WindowsTargets};
#[cfg(windows)]
pub use service::{TunAuthorization, TunRegistration, WindowsHelper, helper_command};
pub use system_state::{ProxyConfig, ProxyOptions, ProxyOs, ProxyPatch, ProxyTakeover};
pub use tun::{AdapterDns, DnsTakeover, TunPort, TunTarget, adapter_alias};

fn issue(code: ErrorCode, field: &str, retryable: bool) -> AppError {
    AppError {
        field: Some(field.into()),
        retryable,
        ..AppError::new(code)
    }
}

fn unavailable(field: &str) -> AppError {
    issue(ErrorCode::NetworkUnavailable, field, true)
}
