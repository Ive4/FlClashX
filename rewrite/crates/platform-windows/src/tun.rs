use std::{io, net::Ipv4Addr, path::Path};

use async_trait::async_trait;
use flclash_contracts::model::{AppError, ErrorCode, Sequence, SessionId};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::{issue, journal::Journal, unavailable};

#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct TunTarget {
    pub core_pid: u32,
    pub adapter: Uuid,
    pub resolver: Option<Ipv4Addr>,
}

pub fn adapter_alias(session: &SessionId) -> String {
    format!("FlClashX-{}", session.0)
}

#[async_trait]
pub trait TunPort: Send + Sync + 'static {
    async fn reconcile(
        &self,
        session: &SessionId,
        sequence: &Sequence,
        target: Option<&TunTarget>,
    ) -> Result<(), AppError>;
}

pub trait AdapterDns {
    /// Return None once the interface is gone, or an error if its ownership is unconfirmed.
    fn read(&mut self, session: &SessionId, id: Uuid) -> Result<Option<String>, AppError>;
    fn write(&mut self, session: &SessionId, id: Uuid, dns: &str) -> Result<(), AppError>;
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct DnsChange {
    owner: SessionId,
    adapter: Uuid,
    before: String,
    installed: String,
}

pub struct DnsTakeover<P> {
    os: P,
    journal: Journal,
    change: Option<DnsChange>,
}

impl<P: AdapterDns> DnsTakeover<P> {
    pub fn open(os: P, state_directory: &Path) -> io::Result<Self> {
        let journal = Journal::open(state_directory, "tun-dns.json")?;
        let change = journal.read()?;
        Ok(Self {
            os,
            journal,
            change,
        })
    }

    pub fn apply(&mut self, session: &SessionId, target: &TunTarget) -> Result<(), AppError> {
        if target.core_pid == 0
            || target.adapter.is_nil()
            || target.resolver.is_some_and(|ip| {
                ip.is_unspecified() || ip.is_loopback() || ip.is_broadcast() || ip.is_multicast()
            })
        {
            return Err(issue(ErrorCode::ValidationFailed, "tun", false));
        }
        let before = self
            .os
            .read(session, target.adapter)?
            .ok_or_else(|| unavailable("tun"))?;
        let installed = target.resolver.map(|ip| ip.to_string());
        if let Some(change) = &self.change {
            return if change.owner == *session
                && change.adapter == target.adapter
                && installed.as_ref() == Some(&change.installed)
                && before == change.installed
            {
                Ok(())
            } else {
                Err(issue(ErrorCode::VersionConflict, "tun", true))
            };
        }
        let Some(installed) = installed.filter(|installed| installed != &before) else {
            return Ok(());
        };
        let change = DnsChange {
            owner: session.clone(),
            adapter: target.adapter,
            before,
            installed,
        };
        self.journal
            .write(&change)
            .map_err(|_| unavailable("tun"))?;
        self.change = Some(change);
        let result = self.install();
        if result.is_err() && self.restore().is_err() {
            return Err(unavailable("tun"));
        }
        result
    }

    fn install(&mut self) -> Result<(), AppError> {
        let change = self
            .change
            .as_ref()
            .expect("DNS change journaled before installation");
        self.os
            .write(&change.owner, change.adapter, &change.installed)?;
        match self.os.read(&change.owner, change.adapter)? {
            Some(actual) if actual == change.installed => Ok(()),
            _ => Err(unavailable("tun")),
        }
    }

    pub fn restore(&mut self) -> Result<(), AppError> {
        let Some(change) = &self.change else {
            return Ok(());
        };
        let retry = |error: AppError| AppError {
            retryable: true,
            ..error
        };
        let read = self.os.read(&change.owner, change.adapter).map_err(retry)?;
        if read.as_ref() == Some(&change.installed) {
            self.os
                .write(&change.owner, change.adapter, &change.before)
                .map_err(retry)?;
            let after = self.os.read(&change.owner, change.adapter).map_err(retry)?;
            if after.as_ref() == Some(&change.installed) {
                return Err(unavailable("tun"));
            }
        }
        self.journal.clear().map_err(|_| unavailable("tun"))?;
        self.change = None;
        Ok(())
    }
}
