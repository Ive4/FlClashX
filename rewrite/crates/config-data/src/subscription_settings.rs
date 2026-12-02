use crate::{
    DownloadSettings,
    profiles::{ProfileStore, column_exists, conflict, db, json_column, json_encode, storage_error},
    requests::RequestBatch,
    sources::invalid,
};
use flclash_contracts::{
    config::{
        AppearanceSettings, ApplicationRoute, ApplicationRules, ApplyEffect, ApplyReceipt,
        DesktopSettings, NetworkSettings, SettingsOverrides, SettingsPatch, SettingsState, SubscriptionUserAgent,
        Theme,
    },
    model::{AppError, ErrorCode, ProfileRevision, RequestId},
    runtime::ActiveConfig,
};
use rusqlite::{Connection, Transaction, params};
use std::{collections::HashSet, net::IpAddr};

#[derive(Clone)]
struct SavedSettings {
    revision: i64,
    agent: SubscriptionUserAgent,
    presets: Vec<String>,
    shortcut: Option<String>,
    check_certificate: bool,
    theme: Option<Theme>,
    tun: Option<bool>,
    network_overrides: SettingsOverrides,
}

pub(crate) fn install_schema(tx: &Transaction<'_>) -> Result<(), AppError> {
    if !column_exists(tx, "subscription_settings", "check_certificate")? {
        db(tx.execute_batch(
            "ALTER TABLE subscription_settings ADD COLUMN check_certificate INTEGER NOT NULL DEFAULT 1
             CHECK (check_certificate IN (0, 1));",
        ))?;
    }
    if !column_exists(tx, "subscription_settings", "theme")? {
        db(tx.execute_batch(
            "ALTER TABLE subscription_settings ADD COLUMN theme TEXT
             CHECK (theme IN ('system', 'light', 'dark'));",
        ))?;
    }
    if !column_exists(tx, "subscription_settings", "network_tun")? {
        db(tx.execute_batch(
            "ALTER TABLE subscription_settings ADD COLUMN network_tun INTEGER
             CHECK (network_tun IN (0, 1));",
        ))?;
    }
    Ok(())
}

fn current(connection: &Connection) -> Result<SavedSettings, AppError> {
    let (revision, agent, shortcut, presets, check_certificate, theme, tun, network_overrides): (_, _, _, Option<String>, _, Option<String>, _, _) = db(connection.query_row(
        "SELECT revision, user_agent, toggle_connection_shortcut, user_agent_presets, check_certificate, theme, network_tun, network_overrides
         FROM subscription_settings WHERE singleton = 1",
        [],
        |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?, row.get(4)?, row.get(5)?, row.get(6)?,
            json_column::<SettingsOverrides>(row, "network_overrides")?.unwrap_or_default())),
    ))?;
    Ok(SavedSettings {
        revision,
        network_overrides,
        agent: user_agent(agent),
        tun,
        presets: presets
            .map(|value| serde_json::from_str(&value).map_err(|_| storage_error()))
            .transpose()?
            .unwrap_or_default(),
        shortcut,
        check_certificate,
        theme: theme
            .map(|value| theme_from_name(&value).ok_or_else(storage_error))
            .transpose()?,
    })
}

pub(crate) fn theme_from_name(value: &str) -> Option<Theme> {
    match value {
        "system" => Some(Theme::System),
        "light" => Some(Theme::Light),
        "dark" => Some(Theme::Dark),
        _ => None,
    }
}

fn theme_name(value: Theme) -> &'static str {
    match value {
        Theme::System => "system",
        Theme::Light => "light",
        Theme::Dark => "dark",
    }
}

fn user_agent(custom: Option<String>) -> SubscriptionUserAgent {
    custom
        .map(|value| SubscriptionUserAgent::Custom { value })
        .unwrap_or_default()
}

pub(crate) fn valid_user_agent(value: &str) -> bool {
    value.len() <= 512
        && !value.trim().is_empty()
        && value.bytes().all(|byte| (0x20..=0x7e).contains(&byte))
}

pub(crate) struct RestoredSettings {
    pub kept_user_agent: bool,
    pub certificate_notice: Option<&'static str>,
    pub theme_notice: Option<&'static str>,
}

pub(crate) fn restore_legacy_settings(
    connection: &Connection,
    expected: &ProfileRevision,
    source: Option<&str>,
    source_presets: &[String],
    source_certificate: Option<bool>,
    allow_unverified: bool,
    source_theme: Option<Theme>,
) -> Result<RestoredSettings, AppError> {
    let mut settings = current(connection)?;
    if settings.revision.to_string() != expected.0 {
        return Err(conflict("previewId"));
    }
    let saved = match &settings.agent {
        SubscriptionUserAgent::Default => None,
        SubscriptionUserAgent::Custom { value } => Some(value.as_str()),
    };
    let selected = saved.or(source);
    let initial_count = settings.presets.len();
    let mut seen: HashSet<_> = settings.presets.iter().map(String::as_str).collect();
    let added: Vec<_> = source_presets
        .iter()
        .filter(|preset| seen.insert(preset.as_str()))
        .cloned()
        .collect();
    settings.presets.extend(added);
    let disable_check = source_certificate == Some(false) && allow_unverified;
    let check_certificate = settings.check_certificate && !disable_check;
    let certificate_notice = match source_certificate {
        Some(false) if disable_check => Some("legacyCertificateDisabled"),
        Some(false) => Some("legacyCertificateUnchanged"),
        Some(true) if !settings.check_certificate => Some("legacyCertificateKeptDisabled"),
        _ => None,
    };
    let theme = settings.theme.or(source_theme);
    if selected != saved
        || settings.presets.len() != initial_count
        || check_certificate != settings.check_certificate
        || theme != settings.theme
    {
        let presets = (!settings.presets.is_empty())
            .then(|| json_encode(&settings.presets))
            .transpose()?;
        db(connection.execute(
            "UPDATE subscription_settings SET revision = revision + 1, user_agent = ?1,
             user_agent_presets = ?2, check_certificate = ?3, theme = ?4 WHERE singleton = 1",
            params![selected, presets, check_certificate, theme.map(theme_name)],
        ))?;
    }
    Ok(RestoredSettings {
        kept_user_agent: matches!((saved, source), (Some(saved), Some(source)) if saved != source),
        certificate_notice,
        theme_notice: source_theme.map(|_| {
            if settings.theme.is_some() {
                "legacyThemeExisting"
            } else {
                "legacyThemeRestored"
            }
        }),
    })
}

fn validate_network_overrides(overrides: &SettingsOverrides) -> Result<(), AppError> {
    if overrides.authentication.is_some()
        || overrides.mode.is_some()
        || overrides.allow_lan.is_some()
    {
        return Err(AppError::new(ErrorCode::UnsupportedConfig));
    }
    if overrides.mixed_port == Some(0) {
        return Err(invalid("overrides.mixedPort"));
    }
    if let Some(dns) = &overrides.dns {
        if dns
            .servers
            .iter()
            .any(|server| server.is_empty() || server.chars().any(char::is_whitespace))
        {
            return Err(invalid("overrides.dns.servers"));
        }
        let mut domains = HashSet::new();
        if dns.hosts.iter().any(|host| {
            host.domain.is_empty()
                || host.domain.chars().any(char::is_whitespace)
                || !domains.insert(host.domain.to_ascii_lowercase())
                || host.addresses.is_empty()
                || host
                    .addresses
                    .iter()
                    .any(|address| address.parse::<IpAddr>().is_err())
        }) {
            return Err(invalid("overrides.dns.hosts"));
        }
    }
    Ok(())
}

fn update(
    mut current: SavedSettings,
    patch: &SettingsPatch,
    prepare_shortcut: impl FnOnce(Option<&str>) -> Result<(), AppError>,
) -> Result<SavedSettings, AppError> {
    let SettingsPatch {
        network,
        desktop,
        appearance,
        application_rules: None,
        resources: None,
    } = patch
    else {
        return Err(AppError::new(ErrorCode::UnsupportedConfig));
    };
    if let Some(appearance) = appearance {
        let AppearanceSettings {
            theme,
            locale: None,
            home_sections: None,
        } = appearance
        else {
            return Err(AppError::new(ErrorCode::UnsupportedConfig));
        };
        current.theme = theme.or(current.theme);
    }
    if let Some(network) = network {
        let NetworkSettings {
            subscription_user_agent,
            subscription_user_agent_presets: None,
            subscription_check_certificate,
            system_proxy: None,
            tun,
            vpn_http_proxy: None,
            overrides,
        } = network
        else {
            return Err(AppError::new(ErrorCode::UnsupportedConfig));
        };
        current.tun = tun.or(current.tun);
        if let Some(overrides) = overrides {
            validate_network_overrides(overrides)?;
            current.network_overrides = overrides.clone();
            current.network_overrides.dns = current
                .network_overrides
                .dns
                .filter(|dns| !dns.servers.is_empty() || !dns.hosts.is_empty());
        }
        if let Some(agent) = subscription_user_agent {
            if let SubscriptionUserAgent::Custom { value } = agent
                && !valid_user_agent(value)
            {
                return Err(invalid("subscriptionUserAgent"));
            }
            current.agent = agent.clone();
        }
        if let Some(check_certificate) = subscription_check_certificate {
            current.check_certificate = *check_certificate;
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
        self.read(|connection| {
            db(connection.query_row(
                "SELECT user_agent FROM subscription_settings WHERE singleton = 1",
                [],
                |row| row.get(0).map(user_agent),
            ))
        })
    }

    pub fn subscription_download_settings(&self) -> Result<DownloadSettings, AppError> {
        self.read(|connection| {
            db(connection.query_row(
                "SELECT user_agent, check_certificate FROM subscription_settings WHERE singleton = 1",
                [],
                |row| {
                    let agent = user_agent(row.get(0)?);
                    Ok(DownloadSettings {
                        check_certificate: row.get(1)?,
                        ..DownloadSettings::direct(agent.header_value().into())
                    })
                },
            ))
        })
    }

    pub fn settings(&self) -> Result<SettingsState, AppError> {
        let current = self.read(current)?;
        Ok(SettingsState {
            revision: ProfileRevision(current.revision.to_string()),
            appearance: AppearanceSettings {
                theme: current.theme,
                ..Default::default()
            },
            application_rules: ApplicationRules {
                default_route: ApplicationRoute::Profile {},
                rules: vec![],
            },
            network: NetworkSettings {
                overrides: (current.network_overrides != SettingsOverrides::default()).then_some(current.network_overrides),
                tun: current.tun,
                subscription_user_agent: Some(current.agent),
                subscription_user_agent_presets: (!current.presets.is_empty())
                    .then_some(current.presets),
                subscription_check_certificate: Some(current.check_certificate),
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
                let overrides_changed = next.network_overrides != current.network_overrides;
                let tun_changed = next.tun != current.tun;
                if next.agent != current.agent
                    || next.shortcut != current.shortcut
                    || next.check_certificate != current.check_certificate
                    || next.theme != current.theme
                    || tun_changed || overrides_changed
                {
                    let custom = match next.agent {
                        SubscriptionUserAgent::Default => None,
                        SubscriptionUserAgent::Custom { value } => Some(value),
                    };
                    let overrides = (next.network_overrides != SettingsOverrides::default())
                        .then(|| json_encode(&next.network_overrides))
                        .transpose()?;
                    revision += 1;
                    db(tx.execute(
                        "UPDATE subscription_settings
                         SET revision = ?1, user_agent = ?2, toggle_connection_shortcut = ?3,
                             check_certificate = ?4, theme = ?5, network_tun = ?6, network_overrides = ?7
                         WHERE singleton = 1",
                        params![
                            revision,
                            custom,
                            next.shortcut,
                            next.check_certificate,
                            next.theme.map(theme_name),
                            next.tun,
                            overrides,
                        ],
                    ))?;
                }
                if overrides_changed {
                    db(tx.execute(
                        "UPDATE profile_config_versions SET saved_revision = saved_revision + 1 WHERE singleton = 1",
                        [],
                    ))?;
                }
                let result = Ok(ApplyReceipt {
                    saved_revision: ProfileRevision(revision.to_string()),
                    effect: if tun_changed && active.running_revision.is_some() {
                        ApplyEffect::ReconnectRequired
                    } else if tun_changed || overrides_changed {
                        ApplyEffect::DraftOnly
                    } else {
                        ApplyEffect::LiveUpdate
                    },
                    running_revision: active.running_revision,
                    active_source_ids: active.active_source_ids,
                    issues: vec![],
                });
                batch.save(tx, 0, &result)?;
                Ok(result)
            },
        )?
    }
}
