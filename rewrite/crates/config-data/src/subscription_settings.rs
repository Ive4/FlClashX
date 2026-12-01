use crate::{
    profiles::{ProfileStore, conflict, db},
    requests::RequestBatch,
    sources::invalid,
};
use flclash_contracts::{
    config::{
        ApplicationRoute, ApplicationRules, ApplyEffect, ApplyReceipt, NetworkSettings,
        SettingsPatch, SettingsState, SubscriptionUserAgent,
    },
    model::{AppError, ErrorCode, ProfileRevision, RequestId},
    runtime::ActiveConfig,
};
use rusqlite::{Connection, params};

fn current(connection: &Connection) -> Result<(i64, SubscriptionUserAgent), AppError> {
    db(connection.query_row(
        "SELECT revision, user_agent FROM subscription_settings WHERE singleton = 1",
        [],
        |row| {
            let custom: Option<String> = row.get(1)?;
            Ok((
                row.get(0)?,
                custom
                    .map(|value| SubscriptionUserAgent::Custom { value })
                    .unwrap_or_default(),
            ))
        },
    ))
}

fn selected_agent(patch: &SettingsPatch) -> Result<Option<&SubscriptionUserAgent>, AppError> {
    let SettingsPatch {
        network,
        appearance: None,
        application_rules: None,
        resources: None,
        desktop: None,
    } = patch
    else {
        return Err(AppError::new(ErrorCode::UnsupportedConfig));
    };
    let Some(network) = network else {
        return Ok(None);
    };
    let NetworkSettings {
        subscription_user_agent,
        system_proxy: None,
        tun: None,
        vpn_http_proxy: None,
        overrides: None,
    } = network
    else {
        return Err(AppError::new(ErrorCode::UnsupportedConfig));
    };
    if let Some(SubscriptionUserAgent::Custom { value }) = subscription_user_agent
        && (value.len() > 256
            || value.trim().is_empty()
            || !value.bytes().all(|byte| (0x20..=0x7e).contains(&byte)))
    {
        return Err(invalid("subscriptionUserAgent"));
    }
    Ok(subscription_user_agent.as_ref())
}

impl ProfileStore {
    pub fn subscription_user_agent(&self) -> Result<SubscriptionUserAgent, AppError> {
        self.read(|connection| Ok(current(connection)?.1))
    }

    pub fn subscription_settings(&self) -> Result<SettingsState, AppError> {
        let (revision, agent) = self.read(current)?;
        Ok(SettingsState {
            revision: ProfileRevision(revision.to_string()),
            appearance: Default::default(),
            application_rules: ApplicationRules {
                default_route: ApplicationRoute::Profile {},
                rules: vec![],
            },
            network: NetworkSettings {
                subscription_user_agent: Some(agent),
                ..Default::default()
            },
            resources: Default::default(),
            desktop: Default::default(),
        })
    }

    pub fn save_subscription_settings(
        &self,
        id: RequestId,
        expected: &ProfileRevision,
        patch: &SettingsPatch,
        active: ActiveConfig,
    ) -> Result<ApplyReceipt, AppError> {
        RequestBatch::bind_with(
            self,
            id,
            &("settings.save", expected, patch),
            |tx, batch| {
                if let Some(receipt) = batch.result(tx, 0)? {
                    return Ok(receipt);
                }
                let (mut revision, previous) = current(tx)?;
                let selection = if expected.0 == revision.to_string() {
                    selected_agent(patch)
                } else {
                    Err(conflict("revision"))
                };
                let agent = match selection {
                    Ok(agent) => agent,
                    Err(error) => {
                        let result = Err(error);
                        batch.save(tx, 0, &result)?;
                        return Ok(result);
                    }
                };
                if let Some(agent) = agent.filter(|value| *value != &previous) {
                    let custom = match agent {
                        SubscriptionUserAgent::Default => None,
                        SubscriptionUserAgent::Custom { value } => Some(value),
                    };
                    revision += 1;
                    db(tx.execute("UPDATE subscription_settings SET revision = ?1, user_agent = ?2 WHERE singleton = 1", params![revision, custom]))?;
                }
                let result = Ok(ApplyReceipt {
                    saved_revision: ProfileRevision(revision.to_string()),
                    running_revision: active.running_revision,
                    active_source_ids: active.active_source_ids,
                    issues: vec![],
                    effect: ApplyEffect::LiveUpdate,
                });
                batch.save(tx, 0, &result)?;
                Ok(result)
            },
        )?
    }
}
