use std::{
    io,
    net::SocketAddr,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
};

use async_trait::async_trait;
use flclash_contracts::{
    model::{AppError, ErrorCode, Sequence, SessionId},
    ports::{TakeoverIntent, TakeoverPort, TakeoverReport, TakeoverRequirements},
    runtime::{TakeoverState, TakeoverStatus},
};
use tokio::{sync::Mutex as AsyncMutex, task};

use crate::{ProxyConfig, ProxyOs, ProxyTakeover, TunPort, TunTarget, issue, unavailable};

#[derive(Clone, Default, PartialEq, Eq)]
pub struct WindowsTargets {
    pub listener_ready: bool,
    pub proxy: Option<ProxyConfig>,
    pub tun: Option<TunTarget>,
}

struct Pending {
    sequence: Sequence,
    desired: TakeoverRequirements,
    targets: WindowsTargets,
    cancelled: Arc<AtomicBool>,
}

struct Binding {
    session: SessionId,
    targets: WindowsTargets,
    pending: Option<Pending>,
}

struct CancelOnDrop(Arc<AtomicBool>);

impl Drop for CancelOnDrop {
    fn drop(&mut self) {
        self.0.store(true, Ordering::Release);
    }
}

struct Runtime<P> {
    proxy: ProxyTakeover<P>,
    tun_sequence: u64,
    confirmed_tun: Option<TunTarget>,
    tun_dirty: bool,
}

impl<P> Runtime<P> {
    async fn tun(
        &mut self,
        backend: &impl TunPort,
        session: &SessionId,
        target: Option<&TunTarget>,
    ) -> Result<(), AppError> {
        if target.is_none() && !self.tun_dirty {
            return Ok(());
        }
        self.tun_sequence += 1;
        let sequence = Sequence(self.tun_sequence.to_string());
        let result = backend.reconcile(session, &sequence, target).await;
        match &result {
            Ok(()) => {
                self.confirmed_tun = target.cloned();
                self.tun_dirty = target.is_some();
            }
            Err(error) if error.code == ErrorCode::NetworkUnavailable => {
                self.confirmed_tun = None;
                self.tun_dirty = true;
            }
            Err(_) => {}
        }
        result
    }
}

pub struct WindowsTakeover<P, T> {
    binding: Mutex<Option<Binding>>,
    runtime: Arc<AsyncMutex<Runtime<P>>>,
    tun: Arc<T>,
}

impl<P: ProxyOs, T: TunPort> WindowsTakeover<P, T> {
    pub fn new(proxy: ProxyTakeover<P>, tun: T) -> Self {
        Self {
            binding: Mutex::new(None),
            runtime: Arc::new(AsyncMutex::new(Runtime {
                proxy,
                tun_sequence: 0,
                confirmed_tun: None,
                tun_dirty: false,
            })),
            tun: Arc::new(tun),
        }
    }

    /// Recover any journaled WinINet change before admitting local listener intents.
    pub async fn recovering_proxy(
        open: impl FnOnce() -> io::Result<ProxyTakeover<P>> + Send + 'static,
        tun: T,
    ) -> Result<Self, AppError> {
        let proxy = task::spawn_blocking(move || {
            let mut proxy = open().map_err(crate::system_state::proxy_error)?;
            proxy.restore()?;
            Ok::<_, AppError>(proxy)
        })
        .await
        .map_err(|_| unavailable("systemProxy"))??;
        Ok(Self::new(proxy, tun))
    }

    pub fn bind_session(&self, session: SessionId) -> Result<(), AppError> {
        if session.0.is_nil() {
            return Err(AppError::new(ErrorCode::ValidationFailed));
        }
        let mut binding = self
            .binding
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        match binding.as_ref() {
            Some(bound) if bound.session == session => return Ok(()),
            Some(_) => return Err(AppError::new(ErrorCode::StaleSession)),
            None => {}
        }
        *binding = Some(Binding {
            session,
            targets: WindowsTargets::default(),
            pending: None,
        });
        Ok(())
    }

    pub fn set_targets(
        &self,
        session: &SessionId,
        targets: WindowsTargets,
    ) -> Result<(), AppError> {
        let mut binding = self
            .binding
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        let bound = binding
            .as_mut()
            .filter(|bound| bound.session == *session)
            .ok_or_else(|| AppError::new(ErrorCode::StaleSession))?;
        bound.targets = targets;
        Ok(())
    }

    /// Pass the current host lease's confirmed mixed-listener address.
    pub async fn reconcile_user_proxy(
        &self,
        intent: TakeoverIntent,
        confirmed_listener: Option<SocketAddr>,
    ) -> Result<TakeoverReport, AppError> {
        if intent.desired.tun {
            return Err(issue(ErrorCode::UnsupportedConfig, "systemProxy", false));
        }
        self.reconcile_core(intent, confirmed_listener, None).await
    }

    pub async fn reconcile_core(
        &self,
        intent: TakeoverIntent,
        confirmed_listener: Option<SocketAddr>,
        tun: Option<TunTarget>,
    ) -> Result<TakeoverReport, AppError> {
        let desired = intent.desired;
        if desired.vpn || desired.vpn_http_proxy {
            return Err(issue(ErrorCode::UnsupportedConfig, "systemProxy", false));
        }
        if desired.tun != tun.is_some() || (desired.tun && !desired.local_listener) {
            return Err(issue(ErrorCode::ValidationFailed, "tun", false));
        }
        if (!desired.local_listener && (desired.system_proxy || confirmed_listener.is_some()))
            || confirmed_listener
                .is_some_and(|endpoint| !endpoint.ip().is_loopback() || endpoint.port() == 0)
        {
            return Err(issue(ErrorCode::ValidationFailed, "systemProxy", false));
        }
        let targets = WindowsTargets {
            listener_ready: confirmed_listener.is_some() || tun.is_some(),
            proxy: confirmed_listener.map(|endpoint| ProxyConfig::Manual {
                endpoint,
                bypass: Vec::new(),
            }),
            tun,
        };
        self.reconcile_targets(intent, Some(targets)).await
    }

    fn admit(
        &self,
        intent: &TakeoverIntent,
        supplied_targets: Option<WindowsTargets>,
    ) -> Result<(WindowsTargets, CancelOnDrop), AppError> {
        let sequence = &intent.sequence.0;
        if sequence.is_empty()
            || !sequence.bytes().all(|digit| digit.is_ascii_digit())
            || (sequence.len() != 1 && sequence.starts_with('0'))
        {
            return Err(AppError::new(ErrorCode::ValidationFailed));
        }
        let mut binding = self
            .binding
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        let bound = binding
            .as_mut()
            .filter(|bound| bound.session == intent.session_id)
            .ok_or_else(|| AppError::new(ErrorCode::StaleSession))?;
        let target_is_supplied = supplied_targets.is_some();
        let mut targets = supplied_targets.unwrap_or_else(|| bound.targets.clone());
        if let Some(previous) = &bound.pending {
            if intent.sequence < previous.sequence {
                return Err(AppError::new(ErrorCode::StaleSession));
            }
            if intent.sequence == previous.sequence {
                if intent.desired != previous.desired
                    || (target_is_supplied && targets != previous.targets)
                {
                    return Err(AppError::new(ErrorCode::VersionConflict));
                }
                targets = previous.targets.clone();
            }
            previous.cancelled.store(true, Ordering::Release);
        }
        let cancelled = Arc::new(AtomicBool::new(false));
        bound.pending = Some(Pending {
            sequence: intent.sequence.clone(),
            desired: intent.desired,
            targets: targets.clone(),
            cancelled: cancelled.clone(),
        });
        Ok((targets, CancelOnDrop(cancelled)))
    }

    async fn reconcile_targets(
        &self,
        intent: TakeoverIntent,
        supplied_targets: Option<WindowsTargets>,
    ) -> Result<TakeoverReport, AppError> {
        let (targets, cancel_on_drop) = self.admit(&intent, supplied_targets)?;
        let mut runtime = self.runtime.clone().lock_owned().await;
        let cancelled = cancel_on_drop.0.clone();
        let tun = self.tun.clone();
        // Keep the lease through a dropped reply so later intents can restore uncertain writes.
        task::spawn(async move {
            check_current(&cancelled)?;
            let TakeoverIntent { session_id, sequence, desired } = intent;
            let tun_target = targets.tun.as_ref().filter(|_| desired.tun);
            let new_tun = tun_target.is_some() && runtime.confirmed_tun.as_ref() != tun_target;
            let tun_result = if desired.tun && tun_target.is_none() {
                Err(unavailable("tun"))
            } else {
                runtime.tun(tun.as_ref(), &session_id, tun_target).await
            };
            let proxy_cancelled = cancelled.clone();
            let proxy_session = session_id.clone();
            let (mut runtime, proxy_result) = task::spawn_blocking(move || {
                let result = if !desired.system_proxy {
                    runtime.proxy.restore().map(|()| false)
                } else {
                    check_current(&proxy_cancelled).and_then(|()| {
                        match targets.proxy.as_ref().filter(|_| targets.listener_ready) {
                            Some(config) => runtime.proxy.apply(&proxy_session, config),
                            None => Err(unavailable("systemProxy")),
                        }
                    })
                };
                (runtime, result)
            })
            .await
            .map_err(|_| unavailable("systemProxy"))?;

            if cancelled.load(Ordering::Acquire) {
                if new_tun
                    && (tun_result.is_ok()
                        || matches!(&tun_result, Err(error) if error.code == ErrorCode::NetworkUnavailable))
                {
                    let _ = runtime.tun(tun.as_ref(), &session_id, None).await;
                }
                if matches!(proxy_result, Ok(true)) {
                    let _ = task::spawn_blocking(move || runtime.proxy.restore()).await;
                }
                return Err(AppError::new(ErrorCode::StaleSession));
            }

            let mut issues = Vec::new();
            let listener = if targets.listener_ready || !desired.local_listener {
                Ok(())
            } else {
                Err(unavailable("localListener"))
            };
            let status = TakeoverState {
                local_listener: status(desired.local_listener, listener, &mut issues),
                system_proxy: status(desired.system_proxy, proxy_result, &mut issues),
                tun: status(desired.tun, tun_result, &mut issues),
                vpn: unsupported(desired.vpn, "vpn", &mut issues),
                vpn_http_proxy: unsupported(desired.vpn_http_proxy, "vpnHttpProxy", &mut issues),
            };
            Ok(TakeoverReport { session_id, sequence, status, issues })
        })
        .await
        .map_err(|_| unavailable("takeover"))?
    }
}

#[cfg(windows)]
impl WindowsTakeover<crate::WinInetProxy, crate::WindowsHelper> {
    pub async fn open_for_current_user() -> Result<Self, AppError> {
        Self::recovering_proxy(
            crate::WinInetProxy::open_for_current_user,
            crate::WindowsHelper,
        )
        .await
    }
}

#[async_trait]
impl<P: ProxyOs, T: TunPort> TakeoverPort for WindowsTakeover<P, T> {
    async fn reconcile(&self, intent: TakeoverIntent) -> Result<TakeoverReport, AppError> {
        self.reconcile_targets(intent, None).await
    }
}

fn check_current(cancelled: &AtomicBool) -> Result<(), AppError> {
    if cancelled.load(Ordering::Acquire) {
        Err(AppError::new(ErrorCode::StaleSession))
    } else {
        Ok(())
    }
}

fn status<T>(
    enabled: bool,
    result: Result<T, AppError>,
    issues: &mut Vec<AppError>,
) -> TakeoverStatus {
    match result {
        Err(error) => {
            issues.push(error);
            TakeoverStatus::Failed
        }
        Ok(_) if enabled => TakeoverStatus::On,
        Ok(_) => TakeoverStatus::Off,
    }
}

fn unsupported(enabled: bool, field: &str, issues: &mut Vec<AppError>) -> TakeoverStatus {
    if enabled {
        issues.push(issue(ErrorCode::UnsupportedConfig, field, false));
    }
    TakeoverStatus::Unsupported
}
