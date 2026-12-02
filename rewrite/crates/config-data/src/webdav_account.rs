use flclash_contracts::{
    backup::{CloudAccountId, WebDavAccount, WebDavAccountInput},
    model::{AppError, CredentialRef, RequestId},
};
use rusqlite::{Connection, OptionalExtension, Transaction, params};
use url::Url;
use zeroize::Zeroizing;

use crate::{
    ProfileStore,
    credentials::PendingCredential,
    profiles::{conflict, db, json_column, json_encode},
    requests::RequestBatch,
    sources::invalid,
};

pub(crate) fn install_schema(tx: &Transaction<'_>) -> Result<(), AppError> {
    db(tx.execute_batch(
        "CREATE TABLE IF NOT EXISTS webdav_account (
            singleton INTEGER PRIMARY KEY CHECK (singleton = 1),
            account_id TEXT NOT NULL, base_url TEXT NOT NULL, file_name TEXT NOT NULL,
            username TEXT NOT NULL, credential TEXT
        )",
    ))
}

fn current(
    connection: &Connection,
) -> Result<Option<(WebDavAccount, Option<CredentialRef>)>, AppError> {
    db(connection.query_row(
        "SELECT account_id, base_url, file_name, username, credential FROM webdav_account WHERE singleton = 1",
        [],
        |row| {
            let credential = json_column::<CredentialRef>(row, "credential")?;
            Ok((WebDavAccount {
                id: json_column(row, "account_id")?.ok_or(rusqlite::Error::InvalidQuery)?,
                base_url: row.get("base_url")?,
                file_name: row.get("file_name")?,
                username: row.get("username")?,
                has_password: credential.is_some(),
            }, credential))
        },
    ).optional())
}

fn account_url(value: &str) -> Result<Url, AppError> {
    let bad_url = || invalid("webDavUrl");
    let mut url = Url::parse(value.trim()).map_err(|_| bad_url())?;
    if !matches!(url.scheme(), "http" | "https")
        || url.host().is_none()
        || !url.username().is_empty()
        || url.password().is_some()
        || url.query().is_some()
        || url.fragment().is_some()
    {
        return Err(bad_url());
    }
    if !url.path().ends_with('/') {
        url.path_segments_mut().map_err(|_| bad_url())?.push("");
    }
    Ok(url)
}

impl ProfileStore {
    pub fn webdav_account(&self) -> Result<Option<WebDavAccount>, AppError> {
        self.read(current)
            .map(|binding| binding.map(|(account, _)| account))
    }

    pub fn webdav_connection(
        &self,
        id: &CloudAccountId,
    ) -> Result<(WebDavAccount, Option<Zeroizing<String>>), AppError> {
        let (account, credential) = self
            .read(current)?
            .filter(|(account, _)| &account.id == id)
            .ok_or_else(|| conflict("webDavAccount"))?;
        let password = credential
            .as_ref()
            .map(|reference| {
                self.io
                    .resolve_credential(reference)
                    .map_err(|error| error.app_error("webDavPassword"))
            })
            .transpose()?;
        Ok((account, password))
    }

    pub fn save_webdav(
        &self,
        request: RequestId,
        input: &WebDavAccountInput,
    ) -> Result<WebDavAccount, AppError> {
        let base_url = account_url(&input.base_url)?.to_string();
        let file_name = input.file_name.trim();
        if file_name.is_empty()
            || file_name.len() > 255
            || matches!(file_name, "." | "..")
            || file_name.contains(['/', '\\'])
            || file_name.chars().any(char::is_control)
        {
            return Err(invalid("webDavFileName"));
        }
        let username = input.username.trim();
        if username.contains(':') || username.chars().any(char::is_control) {
            return Err(invalid("webDavUsername"));
        }
        if input.password.as_ref().is_some_and(|password| {
            password.len() > 4096
                || password.chars().any(char::is_control)
                || (username.is_empty() && !password.is_empty())
        }) {
            return Err(invalid("webDavPassword"));
        }
        let id = CloudAccountId(request.0);
        let (account, pending, retired) = RequestBatch::bind_with(
            self,
            request,
            &("webdav.save", input),
            |tx, batch| {
                if let Some(account) = batch.result(tx, 0)? {
                    return Ok((account, None, None));
                }
                let previous = current(tx)?;
                if previous.as_ref().map(|(account, _)| &account.id) != input.expected.as_ref() {
                    return Err(conflict("webDavAccount"));
                }
                let mut pending = None;
                let mut retired = None;
                let credential = match (input.password.as_deref(), &previous) {
                    (None, Some((old, Some(reference)))) => {
                        if old.base_url != base_url || old.username != username {
                            return Err(invalid("webDavPassword"));
                        }
                        Some(reference.clone())
                    }
                    (password, _) => {
                        pending = password
                            .filter(|value| !value.is_empty())
                            .map(|value| {
                                PendingCredential::store(&*self.io, value, "webDavPassword")
                            })
                            .transpose()?;
                        retired = previous.and_then(|(_, secret)| secret);
                        pending.as_ref().map(|secret| secret.reference().clone())
                    }
                };
                let account = WebDavAccount {
                    id,
                    base_url,
                    file_name: file_name.into(),
                    username: username.into(),
                    has_password: credential.is_some(),
                };
                db(tx.execute(
                "INSERT INTO webdav_account VALUES (1,?1,?2,?3,?4,?5)
                 ON CONFLICT(singleton) DO UPDATE SET account_id=excluded.account_id, base_url=excluded.base_url,
                 file_name=excluded.file_name, username=excluded.username, credential=excluded.credential",
                params![json_encode(&account.id)?, account.base_url, account.file_name, account.username,
                    credential.as_ref().map(json_encode).transpose()?],
            ))?;
                batch.save(tx, 0, &account)?;
                Ok((account, pending, retired))
            },
        )?;
        if let Some(secret) = pending {
            secret.retain();
        }
        if let Some(secret) = retired {
            self.io.discard_credential(&secret);
        }
        Ok(account)
    }

    pub fn remove_webdav(&self, request: RequestId, id: &CloudAccountId) -> Result<(), AppError> {
        let retired =
            RequestBatch::bind_with(self, request, &("webdav.remove", id), |tx, batch| {
                if batch.result::<bool>(tx, 0)?.is_some() {
                    return Ok(None);
                }
                let (_, credential) = current(tx)?
                    .filter(|(account, _)| &account.id == id)
                    .ok_or_else(|| conflict("webDavAccount"))?;
                db(tx.execute("DELETE FROM webdav_account WHERE singleton = 1", []))?;
                batch.save(tx, 0, &true)?;
                Ok(credential)
            })?;
        if let Some(secret) = retired {
            self.io.discard_credential(&secret);
        }
        Ok(())
    }
}
