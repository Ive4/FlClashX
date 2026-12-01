use crate::{
    profiles::{ProfileStore, conflict, db},
    requests::RequestBatch,
    sources::invalid,
};
use flclash_contracts::{
    config::{
        ApplicationRoute, ApplicationRules, ApplyEffect, ApplyReceipt, DesktopSettings,
        NetworkSettings, SettingsPatch, SettingsState, SubscriptionUserAgent,
    },
    model::{AppError, ErrorCode, ProfileRevision, RequestId},
    runtime::ActiveConfig,
};
use rusqlite::{Connection, params};

#[derive(Clone)]
struct SavedSettings {
    revision: i64,
    agent: SubscriptionUserAgent,
    shortcut: Option<String>,
}

fn current(connection: &Connection) -> Result<SavedSettings, AppError> {
    db(connection.query_row(
        "SELECT revision, user_agent, toggle_connection_shortcut FROM subscription_settings WHERE singleton = 1",
        [],
        |row| {
            let custom: Option<String> = row.get(1)?;
            Ok(SavedSettings {
                revision: row.get(0)?,
                agent: custom
                    .map(|value| SubscriptionUserAgent::Custom { value })
                    .unwrap_or_default(),
                shortcut: row.get(2)?,
            })
        },
    ))
}

pub(crate) fn valid_user_agent(value: &str) -> bool {
    value.len() <= 256
        && !value.trim().is_empty()
        && value.bytes().all(|byte| (0x20..=0x7e).contains(&byte))
}

pub(crate) fn restore_legacy_user_agent(
    connection: &Connection,
    expected: &ProfileRevision,
    source: Option<&str>,
) -> Result<bool, AppError> {
    let settings = current(connection)?;
    if settings.revision.to_string() != expected.0 {
        return Err(conflict("previewId"));
    }
    let Some(source) = source else {
        return Ok(false);
    };
    if let SubscriptionUserAgent::Custom { value } = settings.agent {
        return Ok(value != source);
    }
    db(connection.execute(
        "UPDATE subscription_settings SET revision = revision + 1, user_agent = ?1 WHERE singleton = 1",
        [source],
    ))?;
    Ok(false)
}

fn update(
    mut current: SavedSettings,
    patch: &SettingsPatch,
    prepare_shortcut: impl FnOnce(Option<&str>) -> Result<(), AppError>,
) -> Result<SavedSettings, AppError> {
    let SettingsPatch {
        network,
        desktop,
        appearance: None,
        application_rules: None,
        resources: None,
    } = patch
    else {
        return Err(AppError::new(ErrorCode::UnsupportedConfig));
    };
    if let Some(network) = network {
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
        if let Some(agent) = subscription_user_agent {
            if let SubscriptionUserAgent::Custom { value } = agent
                && !valid_user_agent(value)
            {
                return Err(invalid("subscriptionUserAgent"));
            }
            current.agent = agent.clone();
        }
    }
    if let Some(desktop) = desktop {
        let DesktopSettings {
            toggle_connection_shortcut,
            run_in_background: None,
            silent_start: None,
        } = desktop
        else {
            return Err(AppError::new(ErrorCode::UnsupportedConfig));
        };
        if let Some(shortcut) = toggle_connection_shortcut {
            if shortcut.len() > 128 || !shortcut.bytes().all(|byte| (0x20..=0x7e).contains(&byte)) {
                return Err(invalid("toggleConnectionShortcut"));
            }
            let shortcut = shortcut.trim();
            let shortcut = (!shortcut.is_empty()).then_some(shortcut);
            prepare_shortcut(shortcut)?;
            current.shortcut = shortcut.map(str::to_owned);
        }
    }
    Ok(current)
}

impl ProfileStore {
    pub fn subscription_user_agent(&self) -> Result<SubscriptionUserAgent, AppError> {
        self.read(|connection| Ok(current(connection)?.agent))
    }

    pub fn settings(&self) -> Result<SettingsState, AppError> {
        let current = self.read(current)?;
        Ok(SettingsState {
            revision: ProfileRevision(current.revision.to_string()),
            appearance: Default::default(),
            application_rules: ApplicationRules {
                default_route: ApplicationRoute::Profile {},
                rules: vec![],
            },
            network: NetworkSettings {
                subscription_user_agent: Some(current.agent),
                ..Default::default()
            },
            resources: Default::default(),
            desktop: DesktopSettings {
                toggle_connection_shortcut: current.shortcut,
                ..Default::default()
            },
            connection_shortcut_status: None,
        })
    }

    pub fn save_settings(
        &self,
        id: RequestId,
        expected: &ProfileRevision,
        patch: &SettingsPatch,
        active: ActiveConfig,
        prepare_shortcut: impl FnOnce(Option<&str>) -> Result<(), AppError>,
    ) -> Result<ApplyReceipt, AppError> {
        RequestBatch::bind_with(
            self,
            id,
            &("settings.save", expected, patch),
            |tx, batch| {
                if let Some(receipt) = batch.result(tx, 0)? {
                    return Ok(receipt);
                }
                let current = current(tx)?;
                let mut revision = current.revision;
                let next = if expected.0 == revision.to_string() {
                    update(current.clone(), patch, prepare_shortcut)
                } else {
                    Err(conflict("revision"))
                };
                let next = match next {
                    Ok(next) => next,
                    Err(error) => {
                        let result = Err(error);
                        batch.save(tx, 0, &result)?;
                        return Ok(result);
                    }
                };
                if next.agent != current.agent || next.shortcut != current.shortcut {
                    let custom = match next.agent {
                        SubscriptionUserAgent::Default => None,
                        SubscriptionUserAgent::Custom { value } => Some(value),
                    };
                    revision += 1;
                    db(tx.execute(
                        "UPDATE subscription_settings
                         SET revision = ?1, user_agent = ?2, toggle_connection_shortcut = ?3 WHERE singleton = 1",
                        params![revision, custom, next.shortcut],
                    ))?;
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
