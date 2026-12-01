#![deny(unsafe_code)]

mod journal;
pub mod launch;
#[cfg(target_os = "macos")]
#[allow(unsafe_code)]
mod native;
pub mod system_state;
pub mod tun;

#[cfg(target_os = "macos")]
pub use native::app::{MacEventObserver, NetworkObservation, PowerState};

use async_trait::async_trait;
use flclash_contracts::{
    model::{AppError, ErrorCode},
    ports::{TakeoverIntent, TakeoverPort, TakeoverReport, TakeoverRequirements},
    runtime::{EventCursor, TakeoverState, TakeoverStatus},
};
use std::{
    path::PathBuf,
    sync::{Arc, Mutex},
};
use system_state::{NetworkOwnership, NetworkPort, Protocol, TakeoverSettings};
use tun::{TunDns, TunPermission};

pub struct MacTakeover(Arc<Mutex<State>>);

struct State {
    cursor: Option<EventCursor>,
    network: NetworkOwnership,
    permission: Arc<dyn TunPermission>,
    settings: TakeoverSettings,
    status: TakeoverState,
}

impl MacTakeover {
    /// Open a journal in the exclusive host's private state directory.
    pub fn with_recovery_file(
        network: Arc<dyn NetworkPort>,
        permission: Arc<dyn TunPermission>,
        settings: TakeoverSettings,
        path: PathBuf,
    ) -> Result<Self, AppError> {
        let network = NetworkOwnership::with_recovery_file(network, path)?;
        Ok(Self::with_network(network, permission, settings))
    }

    pub fn new(
        network: Arc<dyn NetworkPort>,
        permission: Arc<dyn TunPermission>,
        settings: TakeoverSettings,
    ) -> Self {
        Self::with_network(NetworkOwnership::new(network), permission, settings)
    }

    fn with_network(
        network: NetworkOwnership,
        permission: Arc<dyn TunPermission>,
        settings: TakeoverSettings,
    ) -> Self {
        Self(Arc::new(Mutex::new(State {
            cursor: None,
            network,
            permission,
            settings,
            status: TakeoverState {
                local_listener: TakeoverStatus::Off,
                system_proxy: TakeoverStatus::Off,
                tun: TakeoverStatus::Off,
                vpn: TakeoverStatus::Off,
                vpn_http_proxy: TakeoverStatus::Off,
            },
        })))
    }
}

#[async_trait]
impl TakeoverPort for MacTakeover {
    async fn reconcile(&self, intent: TakeoverIntent) -> Result<TakeoverReport, AppError> {
        let state = self.0.clone();
        tokio::task::spawn_blocking(move || {
            state
                .lock()
                .map_err(|_| unavailable("takeover"))?
                .reconcile(intent)
        })
        .await
        .map_err(|_| unavailable("takeover"))?
    }
}

impl State {
    fn reconcile(&mut self, intent: TakeoverIntent) -> Result<TakeoverReport, AppError> {
        let sequence = &intent.sequence.0;
        if sequence.is_empty()
            || !sequence.bytes().all(|byte| byte.is_ascii_digit())
            || (sequence.len() > 1 && sequence.starts_with('0'))
        {
            return Err(issue(ErrorCode::ValidationFailed, "sequence", false));
        }
        if self.cursor.as_ref().is_some_and(|cursor| {
            cursor.session_id != intent.session_id || cursor.sequence >= intent.sequence
        }) {
            return Err(AppError::new(ErrorCode::StaleSession));
        }
        self.cursor = Some(EventCursor {
            session_id: intent.session_id.clone(),
            sequence: intent.sequence.clone(),
        });

        let desired = intent.desired;
        let mut status = self.status.clone();
        let mut issues = self.preflight(desired, &mut status);
        if issues.is_empty() {
            let proxy = self
                .settings
                .proxy
                .as_ref()
                .filter(|_| desired.system_proxy);
            let dns = desired.tun.then_some(&self.settings.tun_dns);
            let outcome = self.network.reconcile(proxy, dns);
            status.local_listener = enabled(desired.local_listener);
            status.system_proxy = outcome.proxy;
            status.tun = if desired.tun
                && self.settings.tun_dns == TunDns::Preserve
                && outcome.dns == TakeoverStatus::Off
            {
                TakeoverStatus::On
            } else {
                outcome.dns
            };
            issues = outcome.issues;
            self.status = status.clone();
        }
        Ok(TakeoverReport {
            session_id: intent.session_id,
            sequence: intent.sequence,
            status,
            issues,
        })
    }

    fn preflight(
        &self,
        desired: TakeoverRequirements,
        status: &mut TakeoverState,
    ) -> Vec<AppError> {
        let mut issues = Vec::new();
        if desired.tun {
            let tun = self
                .permission
                .check()
                .and_then(|()| self.settings.tun_dns.validate());
            if let Err(error) = tun {
                status.tun = if error.code == ErrorCode::UnsupportedConfig {
                    TakeoverStatus::Unsupported
                } else {
                    TakeoverStatus::Failed
                };
                issues.push(Protocol::Dns.label(error));
            }
        }
        if desired.system_proxy {
            let proxy = self
                .settings
                .proxy
                .as_ref()
                .ok_or_else(|| issue(ErrorCode::ValidationFailed, "systemProxy", false));
            if let Err(error) = proxy.and_then(|mode| mode.validate()) {
                status.system_proxy = TakeoverStatus::Failed;
                issues.push(error);
            }
        }
        if desired.vpn {
            status.vpn = TakeoverStatus::Unsupported;
            issues.push(issue(ErrorCode::UnsupportedConfig, "vpn", false));
        }
        if desired.vpn_http_proxy {
            status.vpn_http_proxy = TakeoverStatus::Unsupported;
            issues.push(issue(ErrorCode::UnsupportedConfig, "vpnHttpProxy", false));
        }
        issues
    }
}

fn enabled(value: bool) -> TakeoverStatus {
    if value {
        TakeoverStatus::On
    } else {
        TakeoverStatus::Off
    }
}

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
