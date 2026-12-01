use crate::{
    enabled, issue,
    journal::{Journal, SavedSettings},
    tun::TunDns,
    unavailable,
};
use flclash_contracts::{
    model::{AppError, ErrorCode},
    runtime::TakeoverStatus,
};
use plist::{Dictionary, Value};
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, BTreeSet},
    num::NonZeroU16,
    path::PathBuf,
    sync::Arc,
};
use url::{Host, Url};

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq, PartialOrd, Ord)]
pub struct ServiceId(pub String);

#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq, PartialOrd, Ord)]
pub enum Protocol {
    Proxies,
    Dns,
}

const HTTP: &[&str] = &["HTTPEnable", "HTTPProxy", "HTTPPort", "HTTPUser"];
const HTTPS: &[&str] = &["HTTPSEnable", "HTTPSProxy", "HTTPSPort", "HTTPSUser"];
const SOCKS: &[&str] = &["SOCKSEnable", "SOCKSProxy", "SOCKSPort", "SOCKSUser"];
const PAC: &[&str] = &[
    "ProxyAutoConfigEnable",
    "ProxyAutoConfigURLString",
    "ProxyAutoConfigJavaScript",
];
const DISCOVERY: &[&str] = &["ProxyAutoDiscoveryEnable"];
const BYPASS: &[&str] = &["ExceptionsList"];

impl Protocol {
    pub(crate) fn field(self) -> &'static str {
        match self {
            Self::Proxies => "systemProxy",
            Self::Dns => "tun",
        }
    }

    pub(crate) fn label(self, mut error: AppError) -> AppError {
        if error.field.is_none() {
            error.field = Some(self.field().into());
        }
        error
    }

    fn groups(self) -> &'static [&'static [&'static str]] {
        match self {
            Self::Proxies => &[HTTP, HTTPS, SOCKS, PAC, DISCOVERY, BYPASS],
            Self::Dns => &[&["ServerAddresses"]],
        }
    }
}

pub enum ProxyMode {
    Manual {
        port: NonZeroU16,
        bypass: Vec<String>,
    },
    Pac {
        url: Url,
    },
}

impl ProxyMode {
    pub(crate) fn validate(&self) -> Result<(), AppError> {
        if let Self::Pac { url } = self {
            let loopback = match url.host() {
                Some(Host::Ipv4(ip)) => ip.is_loopback(),
                Some(Host::Ipv6(ip)) => ip.is_loopback(),
                _ => false,
            };
            if url.scheme() != "http"
                || !loopback
                || url.port_or_known_default() == Some(0)
                || !url.username().is_empty()
                || url.password().is_some()
                || url.fragment().is_some()
            {
                return Err(issue(ErrorCode::ValidationFailed, "systemProxy", false));
            }
        }
        Ok(())
    }

    fn settings(&self, mut result: Dictionary) -> Dictionary {
        let manual = matches!(self, Self::Manual { .. });
        for group in [HTTP, HTTPS, SOCKS] {
            result.insert(group[0].into(), u64::from(manual).into());
            if let Self::Manual { port, .. } = self {
                result.insert(group[1].into(), "127.0.0.1".into());
                result.insert(group[2].into(), u64::from(port.get()).into());
                result.remove(group[3]);
            }
        }
        result.insert(PAC[0].into(), u64::from(!manual).into());
        result.insert(DISCOVERY[0].into(), 0_u64.into());
        match self {
            Self::Manual { bypass, .. } if bypass.is_empty() => {
                result.remove(BYPASS[0]);
            }
            Self::Manual { bypass, .. } => {
                result.insert(
                    BYPASS[0].into(),
                    Value::Array(bypass.iter().map(|domain| domain.as_str().into()).collect()),
                );
            }
            Self::Pac { url } => {
                result.insert(PAC[1].into(), url.as_str().into());
                result.remove(PAC[2]);
            }
        }
        result
    }
}

#[derive(Default)]
pub struct TakeoverSettings {
    pub proxy: Option<ProxyMode>,
    pub tun_dns: TunDns,
}

pub enum Update {
    Applied,
    Conflict,
    Missing,
}

pub enum WriteError {
    Unchanged(AppError),
    ActivationPending(AppError),
}

pub trait NetworkPort: Send + Sync {
    fn active_services(&self) -> Result<Vec<ServiceId>, AppError>;
    fn read(&self, service: &ServiceId, protocol: Protocol)
    -> Result<Option<Dictionary>, AppError>;

    /// Compare preferences under the same lock as the commit. Equal inputs retry activation.
    fn compare_and_set(
        &self,
        service: &ServiceId,
        protocol: Protocol,
        expected: &Dictionary,
        replacement: &Dictionary,
    ) -> Result<Update, WriteError>;
}

pub(crate) type Target = (ServiceId, Protocol);

struct OwnedSettings {
    original: Dictionary,
    installed: Dictionary,
    activation_pending: bool,
    restore_pending: bool,
}

impl OwnedSettings {
    fn modified(&self) -> bool {
        self.original != self.installed
    }

    fn restore(
        &mut self,
        network: &dyn NetworkPort,
        (service, protocol): &Target,
    ) -> Result<bool, AppError> {
        if !self.modified() && !self.activation_pending {
            return Ok(false);
        }
        let Some(current) = network.read(service, *protocol)? else {
            return Ok(false);
        };
        let mut replacement = current.clone();
        let mut displaced = false;
        for keys in protocol.groups() {
            if same_values(keys, &self.original, &self.installed) {
                continue;
            }
            if same_values(keys, &current, &self.installed) {
                for key in *keys {
                    match self.original.get(key) {
                        Some(value) => replacement.insert((*key).into(), value.clone()),
                        None => replacement.remove(key),
                    };
                }
            } else if !self.activation_pending || !same_values(keys, &current, &self.original) {
                displaced = true;
            }
        }
        if replacement == current && !self.activation_pending {
            return Ok(displaced);
        }
        match network.compare_and_set(service, *protocol, &current, &replacement) {
            Ok(Update::Applied | Update::Missing) => Ok(displaced),
            Ok(Update::Conflict) => Err(conflict(*protocol)),
            Err(WriteError::Unchanged(error)) => Err(error),
            Err(WriteError::ActivationPending(error)) => {
                self.activation_pending = true;
                Err(error)
            }
        }
    }
}

pub(crate) struct NetworkOwnership {
    port: Arc<dyn NetworkPort>,
    owned: BTreeMap<Target, OwnedSettings>,
    displaced: BTreeSet<Target>,
    journal: Option<Journal>,
    checkpoint_pending: bool,
}

pub(crate) struct NetworkOutcome {
    pub(crate) proxy: TakeoverStatus,
    pub(crate) dns: TakeoverStatus,
    pub(crate) issues: Vec<AppError>,
}

impl NetworkOwnership {
    pub(crate) fn new(port: Arc<dyn NetworkPort>) -> Self {
        Self {
            port,
            owned: BTreeMap::new(),
            displaced: BTreeSet::new(),
            journal: None,
            checkpoint_pending: false,
        }
    }

    pub(crate) fn with_recovery_file(
        port: Arc<dyn NetworkPort>,
        path: PathBuf,
    ) -> Result<Self, AppError> {
        let (journal, settings) = Journal::open(path)?;
        let mut ownership = Self::new(port);
        ownership.journal = Some(journal);
        for saved in settings {
            let previous = ownership.owned.insert(
                saved.target,
                OwnedSettings {
                    original: saved.original,
                    installed: saved.installed,
                    activation_pending: true,
                    restore_pending: true,
                },
            );
            if previous.is_some() {
                return Err(issue(ErrorCode::ValidationFailed, "takeoverJournal", false));
            }
        }
        Ok(ownership)
    }

    pub(crate) fn reconcile(
        &mut self,
        proxy: Option<&ProxyMode>,
        dns: Option<&TunDns>,
    ) -> NetworkOutcome {
        let dns = dns.filter(|mode| **mode != TunDns::Preserve);
        let protocols = [proxy.map(|_| Protocol::Proxies), dns.map(|_| Protocol::Dns)];
        let mut targets = BTreeSet::new();
        let mut issues = Vec::new();
        if proxy.is_some() || dns.is_some() {
            match self.port.active_services() {
                Ok(services) if !services.is_empty() => {
                    for service in services {
                        targets.extend(
                            protocols
                                .into_iter()
                                .flatten()
                                .map(|protocol| (service.clone(), protocol)),
                        );
                    }
                }
                Ok(_) => issues.push(unavailable("networkService")),
                Err(error) => {
                    issues.push(error);
                    // A discovery error cannot distinguish an offline service from a live one.
                    targets.extend(
                        self.owned
                            .keys()
                            .filter(|target| protocols.contains(&Some(target.1)))
                            .cloned(),
                    );
                }
            }
        }

        let obsolete: Vec<_> = self
            .owned
            .iter()
            .filter(|(target, owned)| owned.restore_pending || !targets.contains(*target))
            .map(|(target, _)| target.clone())
            .collect();
        for target in obsolete {
            self.release(&target, &mut issues);
        }
        self.displaced
            .retain(|target| protocols.contains(&Some(target.1)));
        if issues.is_empty() {
            let mut candidate = Vec::new();
            for target in &targets {
                let result = self.apply(target, proxy, dns, &mut candidate);
                if let Err(error) = result {
                    issues.push(target.1.label(error));
                    for installed in candidate.iter().rev() {
                        self.release(installed, &mut issues);
                    }
                    break;
                }
            }
        }
        if self.checkpoint_pending
            && let Err(error) = self.checkpoint()
        {
            issues.push(error);
        }

        NetworkOutcome {
            proxy: self.status(Protocol::Proxies, proxy.is_some(), &targets, &issues),
            dns: self.status(Protocol::Dns, dns.is_some(), &targets, &issues),
            issues,
        }
    }

    fn status(
        &self,
        protocol: Protocol,
        requested: bool,
        targets: &BTreeSet<Target>,
        issues: &[AppError],
    ) -> TakeoverStatus {
        let pending_restore = self
            .owned
            .iter()
            .any(|(target, owned)| target.1 == protocol && owned.restore_pending);
        let missing = requested
            && (targets.is_empty()
                || targets
                    .iter()
                    .any(|target| target.1 == protocol && !self.owned.contains_key(target)));
        if self.checkpoint_pending
            || pending_restore
            || missing
            || (requested
                && issues.iter().any(|error| {
                    matches!(error.field.as_deref(), None | Some("networkService"))
                        || error.field.as_deref() == Some(protocol.field())
                }))
        {
            TakeoverStatus::Failed
        } else {
            enabled(requested)
        }
    }

    fn apply(
        &mut self,
        target: &Target,
        proxy: Option<&ProxyMode>,
        dns: Option<&TunDns>,
        candidate: &mut Vec<Target>,
    ) -> Result<(), AppError> {
        let (service, protocol) = target;
        if self.displaced.contains(target) {
            return Err(conflict(*protocol));
        }
        let original = self
            .port
            .read(service, *protocol)?
            .ok_or_else(|| unavailable(protocol.field()))?;
        if let Some(owned) = self.owned.get(target) {
            if !protocol
                .groups()
                .iter()
                .all(|keys| same_values(keys, &original, &owned.installed))
            {
                return Err(conflict(*protocol));
            }
            return Ok(());
        }
        let installed = match protocol {
            Protocol::Proxies => proxy
                .expect("proxy target requires a mode")
                .settings(original.clone()),
            Protocol::Dns => dns
                .expect("DNS target requires a mode")
                .settings(original.clone())?,
        };
        let modified = original != installed;
        self.owned.insert(
            target.clone(),
            OwnedSettings {
                original: managed(*protocol, &original),
                installed: managed(*protocol, &installed),
                activation_pending: false,
                restore_pending: false,
            },
        );
        if !modified {
            candidate.push(target.clone());
            return Ok(());
        }
        let update = self
            .checkpoint()
            .map_err(WriteError::Unchanged)
            .and_then(|()| {
                self.port
                    .compare_and_set(service, *protocol, &original, &installed)
            });
        let error = match update {
            Ok(Update::Applied) => {
                candidate.push(target.clone());
                return Ok(());
            }
            Err(WriteError::ActivationPending(error)) => {
                self.owned
                    .get_mut(target)
                    .expect("staged before writing")
                    .activation_pending = true;
                candidate.push(target.clone());
                return Err(error);
            }
            Ok(Update::Conflict) => conflict(*protocol),
            Ok(Update::Missing) => unavailable(protocol.field()),
            Err(WriteError::Unchanged(error)) => error,
        };
        self.owned.remove(target);
        self.checkpoint_pending |= self.journal.is_some();
        Err(error)
    }

    fn release(&mut self, target: &Target, issues: &mut Vec<AppError>) {
        let owned = self
            .owned
            .get_mut(target)
            .expect("release only owned settings");
        match owned.restore(self.port.as_ref(), target) {
            Ok(displaced) => {
                if displaced {
                    self.displaced.insert(target.clone());
                }
                self.checkpoint_pending |= self.journal.is_some() && owned.modified();
                self.owned.remove(target);
            }
            Err(mut error) => {
                owned.restore_pending = true;
                error.retryable = true;
                issues.push(target.1.label(error));
            }
        }
    }

    fn checkpoint(&mut self) -> Result<(), AppError> {
        if let Some(journal) = &self.journal {
            self.checkpoint_pending = true;
            journal.save(
                self.owned
                    .iter()
                    .filter(|(_, owned)| owned.modified())
                    .map(|(target, owned)| SavedSettings {
                        target: target.clone(),
                        original: owned.original.clone(),
                        installed: owned.installed.clone(),
                    })
                    .collect(),
            )?;
            self.checkpoint_pending = false;
        }
        Ok(())
    }
}

fn managed(protocol: Protocol, values: &Dictionary) -> Dictionary {
    protocol
        .groups()
        .iter()
        .flat_map(|keys| keys.iter().copied())
        .filter_map(|key| values.get(key).map(|value| (key, value.clone())))
        .collect()
}

fn same_values(keys: &[&str], left: &Dictionary, right: &Dictionary) -> bool {
    keys.iter().all(|key| left.get(key) == right.get(key))
}

fn conflict(protocol: Protocol) -> AppError {
    issue(ErrorCode::VersionConflict, protocol.field(), true)
}

#[cfg(target_os = "macos")]
pub use crate::native::network::MacNetwork;
