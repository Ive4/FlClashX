use crate::{
    ProfileIo,
    profiles::RemoteSubscription,
    sources::{MAX_PROFILE_BYTES, check_size, invalid},
};
use flclash_contracts::model::{AppError, CredentialRef};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::io::{self, Write};
use url::Url;
use zeroize::{Zeroize, Zeroizing};

pub(crate) const PROXY_PASSWORD_MARKER: &str = "<stored credential>";
pub(crate) const PROXY_PASSWORD_POINTER: &str = "/proxies/0/password";

pub(crate) struct PendingCredential<'a> {
    io: &'a dyn ProfileIo,
    reference: CredentialRef,
    retained: bool,
}

impl<'a> PendingCredential<'a> {
    pub fn store(
        io: &'a dyn ProfileIo,
        value: &str,
        field: &'static str,
    ) -> Result<Self, AppError> {
        let reference = io
            .store_credential(value)
            .map_err(|error| error.app_error(field))?;
        Ok(Self {
            io,
            reference,
            retained: false,
        })
    }

    pub fn reference(&self) -> &CredentialRef {
        &self.reference
    }

    pub fn retain(mut self) {
        self.retained = true;
    }
}

impl Drop for PendingCredential<'_> {
    fn drop(&mut self) {
        if !self.retained {
            self.io.discard_credential(&self.reference);
        }
    }
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct RemoteAuthentication {
    pub reference: CredentialRef,
    pub origin: String,
    userinfo_hash: String,
}

impl RemoteAuthentication {
    pub fn new(reference: CredentialRef, url: &Url, userinfo: &str) -> Self {
        Self {
            reference,
            origin: url.origin().ascii_serialization(),
            userinfo_hash: userinfo_hash(userinfo),
        }
    }

    pub fn accepts(&self, userinfo: &str) -> bool {
        self.userinfo_hash == userinfo_hash(userinfo)
    }
}

pub(crate) fn remote_key(url: &Url, userinfo: Option<&str>, remote: &RemoteSubscription) -> String {
    if let Some(userinfo) = userinfo {
        format!("auth:{}:{url}", userinfo_hash(userinfo))
    } else if let Some(auth) = &remote.authentication {
        format!("auth:{}:{url}", auth.userinfo_hash)
    } else {
        url.as_str().into()
    }
}

fn userinfo_hash(userinfo: &str) -> String {
    hex::encode(Sha256::digest(userinfo.as_bytes()))
}

pub(crate) fn take_url_userinfo(url: &mut Url) -> Result<Option<Zeroizing<String>>, AppError> {
    if url.username().is_empty() && url.password().is_none() {
        return Ok(None);
    }
    let mut userinfo = Zeroizing::new(url.username().to_owned());
    if let Some(password) = url.password() {
        userinfo.push(':');
        userinfo.push_str(password);
    }
    url.set_password(None).map_err(|_| invalid("url"))?;
    url.set_username("").map_err(|_| invalid("url"))?;
    Ok(Some(userinfo))
}

pub(crate) fn local_proxy_content(
    template: &str,
    password: &mut Zeroizing<String>,
) -> Result<Zeroizing<String>, AppError> {
    check_size(password.len())?;
    let mut document: Value = serde_json::from_str(template).map_err(|_| invalid("content"))?;
    let Some(Value::String(slot)) = document.pointer_mut(PROXY_PASSWORD_POINTER) else {
        return Err(invalid("content"));
    };
    if slot != PROXY_PASSWORD_MARKER {
        return Err(invalid("content"));
    }
    *slot = std::mem::take(&mut **password);
    let content = serialize_proxy_content(&document);
    if let Some(Value::String(slot)) = document.pointer_mut(PROXY_PASSWORD_POINTER) {
        **password = std::mem::take(slot);
    }
    content
}

fn serialize_proxy_content(document: &Value) -> Result<Zeroizing<String>, AppError> {
    let mut size = ProxyContentSize(0);
    serde_json::to_writer_pretty(&mut size, document).map_err(|error| {
        if error.io_error_kind() == Some(io::ErrorKind::FileTooLarge) {
            invalid("size")
        } else {
            invalid("content")
        }
    })?;
    // Exact capacity avoids reallocating the serialized secret.
    let mut bytes = Zeroizing::new(Vec::with_capacity(size.0));
    serde_json::to_writer_pretty(&mut *bytes, document).map_err(|_| invalid("content"))?;
    String::from_utf8(std::mem::take(&mut *bytes))
        .map(Zeroizing::new)
        .map_err(|error| {
            error.into_bytes().zeroize();
            invalid("content")
        })
}

struct ProxyContentSize(usize);

impl Write for ProxyContentSize {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        let size = self.0.saturating_add(bytes.len());
        if size > MAX_PROFILE_BYTES {
            return Err(io::ErrorKind::FileTooLarge.into());
        }
        self.0 = size;
        Ok(bytes.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}
