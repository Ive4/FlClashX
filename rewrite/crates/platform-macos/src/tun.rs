use crate::issue;
use flclash_contracts::model::{AppError, ErrorCode};
use plist::{Dictionary, Value};
use std::net::IpAddr;

#[derive(Default, PartialEq, Eq)]
pub enum TunDns {
    #[default]
    Preserve,
    Append(Vec<IpAddr>),
    Replace(Vec<IpAddr>),
}

impl TunDns {
    pub(crate) fn validate(&self) -> Result<(), AppError> {
        match self {
            Self::Append(servers) | Self::Replace(servers) if servers.is_empty() => Err(invalid()),
            _ => Ok(()),
        }
    }

    pub(crate) fn settings(&self, mut result: Dictionary) -> Result<Dictionary, AppError> {
        let (servers, mut addresses) = match self {
            Self::Preserve => return Ok(result),
            Self::Replace(servers) => (servers, Vec::new()),
            Self::Append(servers) => {
                let previous = match result.remove("ServerAddresses") {
                    Some(Value::Array(values))
                        if values.iter().all(|value| value.as_string().is_some()) =>
                    {
                        values
                    }
                    None => Vec::new(),
                    Some(_) => return Err(invalid()),
                };
                (servers, previous)
            }
        };
        for server in servers {
            let address = Value::String(server.to_string());
            if !addresses.contains(&address) {
                addresses.push(address);
            }
        }
        result.insert("ServerAddresses".into(), Value::Array(addresses));
        Ok(result)
    }
}

fn invalid() -> AppError {
    issue(ErrorCode::ValidationFailed, "tun", false)
}

pub trait TunPermission: Send + Sync {
    /// Read-only and non-interactive. D1 owns the actual tunnel process lease.
    fn check(&self) -> Result<(), AppError>;
}

#[cfg(target_os = "macos")]
pub use crate::native::app::MacTunService;
