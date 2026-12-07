use crate::{
    DownloadSettings,
    profiles::{
        ProfileStore, column_exists, conflict, db, json_column, json_encode, storage_error,
    },
    requests::RequestBatch,
    sources::invalid,
};
use flclash_contracts::{
    config::{
        AppearanceSettings, ApplicationRules, ApplyEffect, ApplyReceipt, DesktopSettings,
        NetworkSettings, SettingsOverrides, SettingsPatch, SettingsState, SubscriptionUserAgent,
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
    auto_connect: bool,
    run_in_background: bool,
    silent_start: bool,
    check_certificate: bool,
    theme: Option<Theme>,
    application_rules: ApplicationRules,
    network_overrides: SettingsOverrides,
    tun: Option<bool>,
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
    if !column_exists(tx, "subscription_settings", "desktop_auto_connect")? {
        db(tx.execute_batch(
            "ALTER TABLE subscription_settings ADD COLUMN desktop_auto_connect INTEGER NOT NULL DEFAULT 0
             CHECK (desktop_auto_connect IN (0, 1));",
        ))?;
    }
    if !column_exists(tx, "subscription_settings", "desktop_run_in_background")? {
        db(tx.execute_batch(
            "ALTER TABLE subscription_settings ADD COLUMN desktop_run_in_background INTEGER NOT NULL DEFAULT 1
             CHECK (desktop_run_in_background IN (0, 1));",
        ))?;
    }
    if !column_exists(tx, "subscription_settings", "desktop_silent_start")? {
        db(tx.execute_batch(
            "ALTER TABLE subscription_settings ADD COLUMN desktop_silent_start INTEGER NOT NULL DEFAULT 0
             CHECK (desktop_silent_start IN (0, 1));",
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
    let (revision, agent, shortcut, presets, check_certificate, theme, application_rules, network_overrides,
        auto_connect, run_in_background, silent_start, tun): (_, _, _, Option<String>, _, Option<String>, _, _, _, _, _, _) = db(connection.query_row(
        "SELECT revision, user_agent, toggle_connection_shortcut, user_agent_presets, check_certificate, theme,
                application_rules, network_overrides, desktop_auto_connect, desktop_run_in_background,
                desktop_silent_start, network_tun
         FROM subscription_settings WHERE singleton = 1",
        [],
        |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?, row.get(4)?, row.get(5)?,
            json_column::<ApplicationRules>(row, "application_rules")?.unwrap_or_default(),
            json_column::<SettingsOverrides>(row, "network_overrides")?.unwrap_or_default(),
            row.get("desktop_auto_connect")?, row.get("desktop_run_in_background")?,
            row.get("desktop_silent_start")?, row.get("network_tun")?)),
    ))?;
    Ok(SavedSettings {
        revision,
        agent: user_agent(agent),
        presets: presets
            .map(|value| serde_json::from_str(&value).map_err(|_| storage_error()))
            .transpose()?
            .unwrap_or_default(),
        shortcut,
        auto_connect,
        run_in_background,
        silent_start,
        check_certificate,
        theme: theme
            .map(|value| theme_from_name(&value).ok_or_else(storage_error))
            .transpose()?,
        application_rules,
        network_overrides,
        tun,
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
        if dns
            .bootstrap_servers
            .iter()
            .any(|server| server.parse::<IpAddr>().is_err())
        {
            return Err(invalid("overrides.dns.bootstrapServers"));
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
        application_rules,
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
        current.tun = tun.or(current.tun);
        if let Some(overrides) = overrides {
            validate_network_overrides(overrides)?;
            current.network_overrides = overrides.clone();
            current.network_overrides.dns = current
                .network_overrides
                .dns
                .filter(|dns| {
                    !dns.servers.is_empty() || !dns.bootstrap_servers.is_empty() || !dns.hosts.is_empty()
                });
        }
    }
    if let Some(desktop) = desktop {
        let DesktopSettings {
            toggle_connection_shortcut,
            auto_connect,
            run_in_background,
            silent_start,
        } = desktop;
        current.auto_connect = auto_connect.unwrap_or(current.auto_connect);
        current.run_in_background = run_in_background.unwrap_or(current.run_in_background);
        current.silent_start = silent_start.unwrap_or(current.silent_start);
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
    if let Some(rules) = application_rules {
        current.application_rules = rules.clone();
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
        self.read(read_settings)
    }
}

pub(crate) fn read_settings(connection: &Connection) -> Result<SettingsState, AppError> {
    let current = current(connection)?;
    Ok(SettingsState {
        revision: ProfileRevision(current.revision.to_string()),
        appearance: AppearanceSettings {
            theme: current.theme,
            ..Default::default()
        },
        application_rules: current.application_rules,
        network: NetworkSettings {
            subscription_user_agent: Some(current.agent),
            subscription_user_agent_presets: (!current.presets.is_empty())
                .then_some(current.presets),
            subscription_check_certificate: Some(current.check_certificate),
            tun: current.tun,
            overrides: (current.network_overrides != SettingsOverrides::default())
                .then_some(current.network_overrides),
            ..Default::default()
        },
        resources: Default::default(),
        desktop: DesktopSettings {
            toggle_connection_shortcut: current.shortcut,
            auto_connect: Some(current.auto_connect),
            run_in_background: Some(current.run_in_background),
            silent_start: Some(current.silent_start),
        },
        connection_shortcut_status: None,
        login_launch_status: None,
    })
}

impl ProfileStore {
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
                let config_changed = next.application_rules != current.application_rules
                    || next.network_overrides != current.network_overrides;
                let tun_changed = next.tun != current.tun;
                if next.agent != current.agent
                    || next.shortcut != current.shortcut
                    || next.auto_connect != current.auto_connect
                    || next.run_in_background != current.run_in_background
                    || next.silent_start != current.silent_start
                    || next.check_certificate != current.check_certificate
                    || next.theme != current.theme
                    || config_changed
                    || tun_changed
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
                             check_certificate = ?4, theme = ?5, application_rules = ?6, network_overrides = ?7,
                             desktop_auto_connect = ?8, desktop_run_in_background = ?9, desktop_silent_start = ?10,
                             network_tun = ?11
                         WHERE singleton = 1",
                        params![
                            revision,
                            custom,
                            next.shortcut,
                            next.check_certificate,
                            next.theme.map(theme_name),
                            json_encode(&next.application_rules)?,
                            overrides,
                            next.auto_connect,
                            next.run_in_background,
                            next.silent_start,
                            next.tun,
                        ],
                    ))?;
                }
                if config_changed {
                    db(tx.execute(
                        "UPDATE profile_config_versions SET saved_revision = saved_revision + 1 WHERE singleton = 1",
                        [],
                    ))?;
                }
                let result = Ok(ApplyReceipt {
                    saved_revision: ProfileRevision(revision.to_string()),
                    effect: if tun_changed && active.running_revision.is_some() {
                        ApplyEffect::ReconnectRequired
                    } else if config_changed || tun_changed {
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
