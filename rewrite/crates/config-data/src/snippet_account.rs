use flclash_contracts::{
    backup::{CloudAccountId, SnippetAccount, SnippetProvider},
    model::{AppError, CredentialRef, RequestId},
};
use rusqlite::{Connection, OptionalExtension, Transaction, params};
use zeroize::Zeroizing;

use crate::{
    ProfileStore,
    credentials::PendingCredential,
    profiles::{conflict, db, json_column, json_encode, storage_error},
    requests::RequestBatch,
};

pub(crate) fn install_schema(tx: &Transaction<'_>) -> Result<(), AppError> {
    db(tx.execute_batch(
        "CREATE TABLE IF NOT EXISTS snippet_accounts (
            provider TEXT PRIMARY KEY, account_id TEXT NOT NULL UNIQUE, login TEXT NOT NULL,
            owner TEXT NOT NULL, credential TEXT NOT NULL
        )",
    ))
}

struct Binding {
    account: SnippetAccount,
    owner: u64,
    credential: CredentialRef,
}

fn binding(connection: &Connection, key: &str) -> Result<Option<Binding>, AppError> {
    db(connection
        .query_row(
            "SELECT provider, account_id, login, owner, credential FROM snippet_accounts
         WHERE provider = ?1 OR account_id = ?1",
            [key],
            |row| {
                Ok(Binding {
                    account: SnippetAccount {
                        provider: json_column(row, "provider")?
                            .ok_or(rusqlite::Error::InvalidQuery)?,
                        id: json_column(row, "account_id")?.ok_or(rusqlite::Error::InvalidQuery)?,
                        login: row.get("login")?,
                    },
                    owner: row
                        .get::<_, String>("owner")?
                        .parse()
                        .map_err(|_| rusqlite::Error::InvalidQuery)?,
                    credential: json_column(row, "credential")?
                        .ok_or(rusqlite::Error::InvalidQuery)?,
                })
            },
        )
        .optional())
}

impl ProfileStore {
    pub fn snippet_account(
        &self,
        provider: SnippetProvider,
    ) -> Result<Option<SnippetAccount>, AppError> {
        let key = json_encode(&provider)?;
        self.read(|connection| binding(connection, &key).map(|row| row.map(|row| row.account)))
    }

    pub fn snippet_connection(
        &self,
        account: &CloudAccountId,
    ) -> Result<(SnippetAccount, u64, Zeroizing<String>), AppError> {
        let key = json_encode(account)?;
        let binding = self
            .read(|connection| binding(connection, &key))?
            .ok_or_else(|| conflict("snippetAccount"))?;
        let token = self
            .io
            .resolve_credential(&binding.credential)
            .map_err(|err| err.app_error("snippetToken"))?;
        Ok((binding.account, binding.owner, token))
    }

    pub fn save_snippet_account(
        &self,
        request: RequestId,
        provider: SnippetProvider,
        expected: Option<CloudAccountId>,
        owner: u64,
        login: String,
        token: &str,
    ) -> Result<SnippetAccount, AppError> {
        let key = json_encode(&provider)?;
        let account = SnippetAccount {
            id: CloudAccountId(request.0),
            provider,
            login,
        };
        let (saved, pending, retired) =
            RequestBatch::bind_with(
                self,
                request,
                &(
                    "snippet.connect",
                    provider,
                    &expected,
                    owner,
                    &account.login,
                    token,
                ),
                |tx, batch| {
                    if let Some(saved) = batch.result(tx, 0)? {
                        return Ok((saved, None, None));
                    }
                    let previous = binding(tx, &key)?;
                    if previous.as_ref().map(|row| &row.account.id) != expected.as_ref() {
                        return Err(conflict("snippetAccount"));
                    }
                    let pending = PendingCredential::store(&*self.io, token, "snippetToken")?;
                    db(tx.execute(
                    "INSERT INTO snippet_accounts (provider, account_id, login, owner, credential)
                     VALUES (?1,?2,?3,?4,?5) ON CONFLICT(provider) DO UPDATE SET
                     account_id=excluded.account_id, login=excluded.login, owner=excluded.owner,
                     credential=excluded.credential",
                    params![key, json_encode(&account.id)?, account.login, owner.to_string(),
                        json_encode(pending.reference())?],
                ))?;
                    batch.save(tx, 0, &account)?;
                    Ok((
                        account.clone(),
                        Some(pending),
                        previous.map(|row| row.credential),
                    ))
                },
            )?;
        if let Some(token) = pending {
            token.retain();
        }
        if let Some(token) = retired {
            self.io.discard_credential(&token);
        }
        Ok(saved)
    }

    pub fn remove_snippet_account(
        &self,
        request: RequestId,
        provider: SnippetProvider,
        account: &CloudAccountId,
    ) -> Result<(), AppError> {
        let key = json_encode(&provider)?;
        let retired = RequestBatch::bind_with(
            self,
            request,
            &("snippet.disconnect", provider, account),
            |tx, batch| {
                if batch.result::<bool>(tx, 0)?.is_some() {
                    return Ok(None);
                }
                let previous = binding(tx, &key)?
                    .filter(|row| &row.account.id == account)
                    .ok_or_else(|| conflict("snippetAccount"))?;
                if db(tx.execute("DELETE FROM snippet_accounts WHERE provider = ?1", [&key]))? != 1
                {
                    return Err(storage_error());
                }
                batch.save(tx, 0, &true)?;
                Ok(Some(previous.credential))
            },
        )?;
        if let Some(token) = retired {
            self.io.discard_credential(&token);
        }
        Ok(())
    }

    pub fn update_snippet_token(
        &self,
        account: &CloudAccountId,
        token: &str,
    ) -> Result<(), AppError> {
        let key = json_encode(account)?;
        let (pending, retired) = self.write(|tx| {
            let previous = binding(tx, &key)?.ok_or_else(|| conflict("snippetAccount"))?;
            let pending = PendingCredential::store(&*self.io, token, "snippetToken")?;
            db(tx.execute(
                "UPDATE snippet_accounts SET credential = ?1 WHERE account_id = ?2",
                params![json_encode(pending.reference())?, key],
            ))?;
            Ok((pending, previous.credential))
        })?;
        pending.retain();
        self.io.discard_credential(&retired);
        Ok(())
    }
}
