use std::{
    io,
    net::{IpAddr, SocketAddr},
    path::Path,
};

use flclash_contracts::model::{AppError, ErrorCode, SessionId};
use serde::{Deserialize, Serialize};

use crate::{issue, journal::Journal, unavailable};

const PROXY_MODES: u32 = 0x0f;
const MANUAL_PROXY: u32 = 0x02;
const PAC: u32 = 0x04;
const DIRECT: u32 = 0x01;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ProxyConfig {
    Manual {
        endpoint: SocketAddr,
        bypass: Vec<String>,
    },
    Pac {
        endpoint: SocketAddr,
    },
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct ProxyOptions {
    pub flags: u32,
    pub server: String,
    pub bypass: String,
    pub pac_url: String,
}

#[derive(Debug, Default, PartialEq, Eq)]
pub struct ProxyPatch {
    pub flags: Option<u32>,
    pub server: Option<String>,
    pub bypass: Option<String>,
    pub pac_url: Option<String>,
}

pub trait ProxyOs: Send + 'static {
    fn prepare_recovery(&mut self, _owner: &SessionId) -> io::Result<()> {
        Ok(())
    }

    fn read(&mut self) -> io::Result<ProxyOptions>;
    fn write(&mut self, patch: &ProxyPatch) -> io::Result<()>;
    fn notify(&mut self) -> io::Result<()>;
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct ProxyChange {
    owner: SessionId,
    before: ProxyOptions,
    applied: ProxyOptions,
}

impl ProxyChange {
    fn matches(&self, current: &ProxyOptions) -> bool {
        self.applied.flags & PROXY_MODES == current.flags & PROXY_MODES
            && (self.applied.flags & MANUAL_PROXY == 0
                || (self.applied.server == current.server && self.applied.bypass == current.bypass))
            && (self.applied.flags & PAC == 0 || self.applied.pac_url == current.pac_url)
    }

    fn release(&self, current: &ProxyOptions) -> ProxyPatch {
        let before = &self.before;
        let after = &self.applied;
        let managed = current.flags & PROXY_MODES;
        let before_mode = before.flags & PROXY_MODES;
        let applied_mode = after.flags & PROXY_MODES;
        // A new active endpoint takes ownership of the connection mode as well.
        if (managed != before_mode && managed != applied_mode)
            || (after.flags & MANUAL_PROXY != 0
                && current.server != before.server
                && current.server != after.server)
            || (after.flags & PAC != 0
                && current.pac_url != before.pac_url
                && current.pac_url != after.pac_url)
        {
            return ProxyPatch::default();
        }

        let restore = |old: &String, applied: &String, actual: &String| {
            (old != applied && applied == actual).then(|| old.clone())
        };
        ProxyPatch {
            flags: (managed == applied_mode && managed != before_mode)
                .then_some((current.flags & !PROXY_MODES) | before_mode),
            server: restore(&before.server, &after.server, &current.server),
            bypass: restore(&before.bypass, &after.bypass, &current.bypass),
            pac_url: restore(&before.pac_url, &after.pac_url, &current.pac_url),
        }
    }
}

impl ProxyConfig {
    fn candidate(
        &self,
        owner: &SessionId,
        original: &ProxyOptions,
    ) -> Result<ProxyOptions, AppError> {
        let endpoint = match self {
            Self::Manual { endpoint, .. } | Self::Pac { endpoint } => endpoint,
        };
        if !endpoint.ip().is_loopback() || endpoint.port() == 0 {
            return Err(issue(ErrorCode::ValidationFailed, "systemProxy", false));
        }
        let mut applied = original.clone();
        applied.flags &= !PROXY_MODES;
        applied.flags |= DIRECT;
        match self {
            Self::Manual { bypass, .. } => {
                applied.flags |= MANUAL_PROXY;
                applied.server = endpoint.to_string();
                applied.bypass = normalize_bypass(bypass)?;
            }
            Self::Pac { .. } => {
                applied.flags |= PAC;
                applied.pac_url = format!("http://{endpoint}{}", crate::pac::path(owner));
            }
        }
        Ok(applied)
    }
}

fn normalize_bypass(entries: &[String]) -> Result<String, AppError> {
    let mut normalized = Vec::new();
    for raw in entries {
        let entry = raw.trim().trim_end_matches('/');
        if entry.contains([';', '\0', '\n', '\r']) {
            return Err(issue(ErrorCode::ValidationFailed, "systemProxy", false));
        }
        if !entry.is_empty() && entry != "<local>" {
            let entry = match entry.parse::<IpAddr>() {
                Ok(IpAddr::V6(address)) => format!("[{address}]"),
                _ => entry.to_owned(),
            };
            if !normalized.contains(&entry) {
                normalized.push(entry);
            }
        }
    }
    normalized.push("<local>".into());
    Ok(normalized.join(";"))
}

pub(crate) fn proxy_error(error: io::Error) -> AppError {
    if error.kind() == io::ErrorKind::PermissionDenied {
        issue(ErrorCode::PermissionDenied, "systemProxy", true)
    } else {
        unavailable("systemProxy")
    }
}

pub struct ProxyTakeover<P> {
    os: P,
    journal: Journal,
    change: Option<ProxyChange>,
    active: bool,
}

impl<P: ProxyOs> ProxyTakeover<P> {
    pub fn open(os: P, state_directory: &Path) -> io::Result<Self> {
        let journal = Journal::open(state_directory, "proxy.json")?;
        let change = journal.read()?;
        Ok(Self {
            os,
            journal,
            change,
            active: false,
        })
    }

    pub fn apply(&mut self, session: &SessionId, config: &ProxyConfig) -> Result<bool, AppError> {
        if let Some(change) = &self.change
            && self.active
        {
            let expected = config.candidate(session, &change.before)?;
            let actual = self.os.read().map_err(proxy_error)?;
            if change.owner == *session && change.applied == expected && change.matches(&actual) {
                return Ok(false);
            }
            return Err(issue(ErrorCode::VersionConflict, "systemProxy", true));
        }
        self.restore()?;
        let before = self.os.read().map_err(proxy_error)?;
        let applied = config.candidate(session, &before)?;
        let patch = ProxyPatch {
            flags: (before.flags != applied.flags).then_some(applied.flags),
            server: (before.server != applied.server).then(|| applied.server.clone()),
            bypass: (before.bypass != applied.bypass).then(|| applied.bypass.clone()),
            pac_url: (before.pac_url != applied.pac_url).then(|| applied.pac_url.clone()),
        };
        let change = ProxyChange {
            owner: session.clone(),
            before,
            applied,
        };
        self.os.prepare_recovery(session).map_err(proxy_error)?;
        self.journal.write(&change).map_err(proxy_error)?;
        self.change = Some(change);
        let result = self.install(&patch);
        if result.is_err() {
            self.restore()?;
        }
        result.map(|()| {
            self.active = true;
            true
        })
    }

    fn install(&mut self, patch: &ProxyPatch) -> Result<(), AppError> {
        if *patch != ProxyPatch::default() {
            self.os.write(patch).map_err(proxy_error)?;
            self.os.notify().map_err(proxy_error)?;
        }
        let observed = self.os.read().map_err(proxy_error)?;
        if self
            .change
            .as_ref()
            .is_some_and(|change| change.matches(&observed))
        {
            Ok(())
        } else {
            Err(unavailable("systemProxy"))
        }
    }

    pub fn restore(&mut self) -> Result<(), AppError> {
        self.active = false;
        let Some(change) = &self.change else {
            return Ok(());
        };
        let current = self.os.read().map_err(proxy_error)?;
        let patch = change.release(&current);
        if patch != ProxyPatch::default() {
            self.os.write(&patch).map_err(proxy_error)?;
        }
        self.os.notify().map_err(proxy_error)?;
        let observed = self.os.read().map_err(proxy_error)?;
        if change.release(&observed) != ProxyPatch::default() {
            return Err(unavailable("systemProxy"));
        }
        self.journal.clear().map_err(proxy_error)?;
        self.change = None;
        Ok(())
    }

    pub fn restore_if_owned(&mut self, owner: &SessionId) -> Result<(), AppError> {
        if self
            .change
            .as_ref()
            .is_some_and(|change| change.owner == *owner)
        {
            self.restore()?;
        }
        Ok(())
    }
}
