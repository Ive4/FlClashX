use std::{
    collections::VecDeque,
    hash::{DefaultHasher, Hash, Hasher},
    io::Write,
    ops::Range,
    path::Path,
    sync::{Arc, Mutex},
    time::SystemTime,
};

use chrono::{DateTime, SecondsFormat, Utc};
use flclash_contracts::{
    config::ApplyEffect,
    model::{AppError, ErrorCode},
    records::{
        FeedCompleteness, LogLevel, RecordRange, RecordRow, RecordsPage, RecordsQuery, RecordsSort,
    },
    runtime::{AppEvent, RuntimeDelta, RuntimePhase},
    wire::RecordAction,
};
use tokio::sync::broadcast::{Receiver, error::RecvError};
use uuid::Uuid;

const MAX_ROWS: usize = 512;
const MAX_CAPTURES: usize = 4;
const MAX_PAGE_ROWS: usize = 100;
pub(crate) const LOG_ID_PREFIX: &str = "log:";

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Diagnostic {
    HostOpened { safe_mode: bool },
    CoreStarting,
    CoreAwaitingPermission,
    CoreRunning,
    CoreStopping,
    CoreStopped,
    CoreSuspended,
    CoreStartTimedOut,
    CoreExitUnconfirmed,
    CoreFailed(ErrorCode),
    ProfileApply(Result<ApplyEffect, ErrorCode>),
    RecordOperation(RecordOperation, Result<(), ErrorCode>),
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum RecordOperation {
    Close,
    CloseAll,
    ClearDns,
}

impl RecordOperation {
    pub(crate) fn from_action(action: &RecordAction) -> Option<Self> {
        Some(match action {
            RecordAction::Close { .. } => Self::Close,
            RecordAction::CloseAll {} => Self::CloseAll,
            RecordAction::ClearDns {} => Self::ClearDns,
            RecordAction::ExportLogs { .. } => return None,
        })
    }
}

impl From<RuntimePhase> for Diagnostic {
    fn from(phase: RuntimePhase) -> Self {
        match phase {
            RuntimePhase::Starting {} => Self::CoreStarting,
            RuntimePhase::AwaitingPermission { .. } => Self::CoreAwaitingPermission,
            RuntimePhase::Running {} => Self::CoreRunning,
            RuntimePhase::Stopping {} => Self::CoreStopping,
            RuntimePhase::Stopped {} => Self::CoreStopped,
            RuntimePhase::Suspended {} => Self::CoreSuspended,
            RuntimePhase::Failed { error } => match (error.code, error.field.as_deref()) {
                (ErrorCode::NetworkUnavailable, Some("startDeadline")) => Self::CoreStartTimedOut,
                (ErrorCode::NetworkUnavailable, Some("processExitUnconfirmed")) => {
                    Self::CoreExitUnconfirmed
                }
                (code, _) => Self::CoreFailed(code),
            },
        }
    }
}

impl Diagnostic {
    fn display(self) -> (LogLevel, String) {
        let (level, message) = match self {
            Self::HostOpened { safe_mode: false } => (LogLevel::Info, "桌面宿主已启动"),
            Self::HostOpened { safe_mode: true } => (LogLevel::Info, "桌面宿主已进入诊断模式"),
            Self::CoreStarting => (LogLevel::Info, "内核正在启动"),
            Self::CoreAwaitingPermission => (LogLevel::Warning, "内核正在等待权限"),
            Self::CoreRunning => (LogLevel::Info, "内核已就绪"),
            Self::CoreStopping => (LogLevel::Info, "内核正在停止"),
            Self::CoreStopped => (LogLevel::Info, "内核已停止"),
            Self::CoreSuspended => (LogLevel::Info, "内核已暂停"),
            Self::CoreStartTimedOut => {
                return failure("连接启动超时", ErrorCode::NetworkUnavailable);
            }
            Self::CoreExitUnconfirmed => {
                return failure("旧代理核心尚未确认退出", ErrorCode::NetworkUnavailable);
            }
            Self::CoreFailed(code) => return failure("内核运行失败", code),
            Self::ProfileApply(Ok(effect)) => match effect {
                ApplyEffect::DraftOnly => (LogLevel::Info, "配置已保存，等待内核应用"),
                ApplyEffect::LiveUpdate | ApplyEffect::Reload => (LogLevel::Info, "配置已应用"),
                ApplyEffect::ReconnectRequired => (LogLevel::Warning, "配置已保存，需要重新连接"),
            },
            Self::ProfileApply(Err(code)) => return failure("应用配置失败", code),
            Self::RecordOperation(operation, result) => match (operation, result) {
                (RecordOperation::Close, Ok(())) => (LogLevel::Info, "已关闭连接"),
                (RecordOperation::CloseAll, Ok(())) => (LogLevel::Info, "已关闭全部连接"),
                (RecordOperation::ClearDns, Ok(())) => (LogLevel::Info, "已清空 DNS 缓存"),
                (RecordOperation::Close, Err(code)) => return failure("关闭连接失败", code),
                (RecordOperation::CloseAll, Err(code)) => return failure("关闭全部连接失败", code),
                (RecordOperation::ClearDns, Err(code)) => {
                    return failure("清空 DNS 缓存失败", code);
                }
            },
        };
        (level, message.into())
    }
}

fn failure(message: &str, code: ErrorCode) -> (LogLevel, String) {
    let code = match code {
        ErrorCode::UnsupportedConfig => "unsupported_config",
        ErrorCode::PermissionDenied => "permission_denied",
        ErrorCode::ValidationFailed => "validation_failed",
        ErrorCode::VersionConflict => "version_conflict",
        ErrorCode::StaleSession => "stale_session",
        ErrorCode::NetworkUnavailable => "network_unavailable",
        ErrorCode::SignatureInvalid => "signature_invalid",
        ErrorCode::PortInUse => "port_in_use",
    };
    (LogLevel::Error, format!("{message} ({code})"))
}

#[derive(Clone, Copy)]
struct Entry {
    id: u64,
    observed_at: DateTime<Utc>,
    event: Diagnostic,
}

impl Entry {
    fn row(self) -> RecordRow {
        let (level, redacted_message) = self.event.display();
        RecordRow::Log {
            id: format!("{LOG_ID_PREFIX}{}", self.id),
            observed_at: self
                .observed_at
                .to_rfc3339_opts(SecondsFormat::AutoSi, true),
            level,
            redacted_message,
        }
    }
}

struct Capture {
    id: Uuid,
    query: u64,
    rows: Vec<Entry>,
    completeness: FeedCompleteness,
}

#[derive(Default)]
struct Journal {
    next_id: u64,
    rows: VecDeque<Entry>,
    captures: VecDeque<Capture>,
    partial: bool,
}

impl Journal {
    fn record(&mut self, observed_at: DateTime<Utc>, event: Diagnostic) {
        if self.rows.len() == MAX_ROWS {
            self.rows.pop_front();
            self.partial = true;
        }
        self.next_id += 1;
        self.rows.push_back(Entry {
            id: self.next_id,
            observed_at,
            event,
        });
    }

    fn capture(&mut self, query: &RecordsQuery, range: Option<Range<DateTime<Utc>>>, key: u64) {
        let search = query.filters.search.as_deref().unwrap_or_default().trim();
        let mut rows = if query.filters.application_id.is_some()
            || query.filters.outbound.is_some()
            || query.filters.network.is_some()
            || !query.filters.rules.is_empty()
            || search.len() > 256
        {
            Vec::new()
        } else {
            let search = search.to_lowercase();
            self.rows
                .iter()
                .filter(|entry| {
                    range
                        .as_ref()
                        .is_none_or(|range| range.contains(&entry.observed_at))
                        && (search.is_empty()
                            || entry.event.display().1.to_lowercase().contains(&search))
                })
                .copied()
                .collect::<Vec<_>>()
        };
        sort_chronologically(&mut rows);
        if query.sort == RecordsSort::Newest {
            rows.reverse();
        }
        if self.captures.len() == MAX_CAPTURES {
            self.captures.pop_front();
        }
        self.captures.push_back(Capture {
            id: Uuid::new_v4(),
            query: key,
            rows,
            completeness: if self.partial {
                FeedCompleteness::Partial
            } else {
                FeedCompleteness::Complete
            },
        });
    }
}

#[derive(Clone, Default)]
pub(crate) struct Diagnostics(Arc<Mutex<Journal>>);

impl Diagnostics {
    pub(crate) fn record(&self, event: Diagnostic) {
        self.0
            .lock()
            .unwrap()
            .record(SystemTime::now().into(), event);
    }

    pub(crate) fn observe_phases(&self, mut events: Receiver<AppEvent>, phase: RuntimePhase) {
        let journal = Arc::downgrade(&self.0);
        tokio::spawn(async move {
            let mut previous = Some(Diagnostic::from(phase));
            loop {
                let result = events.recv().await;
                let Some(journal) = journal.upgrade() else {
                    return;
                };
                match result {
                    Ok(event) => {
                        if let RuntimeDelta::Phase { phase } = event.delta {
                            let diagnostic = Diagnostic::from(phase);
                            if previous.replace(diagnostic) != Some(diagnostic) {
                                journal
                                    .lock()
                                    .unwrap()
                                    .record(SystemTime::now().into(), diagnostic);
                            }
                        }
                    }
                    Err(RecvError::Lagged(_)) => {
                        journal.lock().unwrap().partial = true;
                        previous = None;
                    }
                    Err(RecvError::Closed) => return,
                }
            }
        });
    }

    pub(crate) fn page(&self, query: RecordsQuery) -> Result<RecordsPage, AppError> {
        if query.limit == 0 {
            return Err(invalid("limit"));
        }
        let range = query.filters.range.as_ref().map(parse_range).transpose()?;
        let mut hasher = DefaultHasher::new();
        (
            query.sort == RecordsSort::Newest,
            query.filters.search.as_deref(),
            query.filters.application_id.as_deref(),
            query.filters.outbound.as_deref(),
            query.filters.network,
            &query.filters.rules,
            range.as_ref(),
        )
            .hash(&mut hasher);
        let key = hasher.finish();
        let mut journal = self.0.lock().unwrap();
        let (capture, start) = match query.cursor {
            Some(cursor) => {
                let (id, offset) = cursor
                    .strip_prefix(LOG_ID_PREFIX)
                    .and_then(|cursor| cursor.split_once(':'))
                    .ok_or_else(|| invalid("cursor"))?;
                let id = Uuid::parse_str(id).map_err(|_| invalid("cursor"))?;
                let capture = journal
                    .captures
                    .iter()
                    .find(|capture| capture.id == id && capture.query == key)
                    .ok_or_else(|| invalid("cursor"))?;
                let offset = offset
                    .parse::<usize>()
                    .ok()
                    .filter(|&offset| offset < capture.rows.len())
                    .ok_or_else(|| invalid("cursor"))?;
                (capture, offset)
            }
            None => {
                journal.capture(&query, range, key);
                (journal.captures.back().expect("created capture"), 0)
            }
        };
        let end = (start + usize::from(query.limit).min(MAX_PAGE_ROWS)).min(capture.rows.len());
        Ok(RecordsPage {
            cursor: (end < capture.rows.len())
                .then(|| format!("{LOG_ID_PREFIX}{}:{end}", capture.id)),
            rows: capture.rows[start..end]
                .iter()
                .map(|entry| entry.row())
                .collect(),
            completeness: capture.completeness,
            rule_options: (query.include_rule_options == Some(true)).then(Vec::new),
        })
    }

    pub(crate) fn detail(&self, id: &str) -> Result<RecordRow, AppError> {
        let id = id
            .strip_prefix(LOG_ID_PREFIX)
            .and_then(|id| id.parse::<u64>().ok())
            .ok_or_else(|| invalid("id"))?;
        let journal = self.0.lock().unwrap();
        journal
            .rows
            .iter()
            .chain(
                journal
                    .captures
                    .iter()
                    .rev()
                    .flat_map(|capture| &capture.rows),
            )
            .find(|entry| entry.id == id)
            .map(|entry| entry.row())
            .ok_or_else(|| invalid("id"))
    }

    pub(crate) fn export(&self, range: &RecordRange) -> Result<LogExport, AppError> {
        let range = parse_range(range)?;
        let mut rows = self
            .0
            .lock()
            .unwrap()
            .rows
            .iter()
            .copied()
            .filter(|entry| range.contains(&entry.observed_at))
            .collect::<Vec<_>>();
        sort_chronologically(&mut rows);
        Ok(LogExport(rows))
    }
}

fn sort_chronologically(rows: &mut [Entry]) {
    rows.sort_unstable_by_key(|entry| (entry.observed_at, entry.id));
}

fn parse_range(range: &RecordRange) -> Result<Range<DateTime<Utc>>, AppError> {
    let parse = |value: &str| {
        DateTime::parse_from_rfc3339(value)
            .map(|value| value.with_timezone(&Utc))
            .map_err(|_| invalid("range"))
    };
    let from = parse(&range.from)?;
    let until = parse(&range.until)?;
    if from >= until {
        return Err(invalid("range"));
    }
    Ok(from..until)
}

fn invalid(field: &str) -> AppError {
    AppError {
        field: Some(field.into()),
        ..AppError::new(ErrorCode::ValidationFailed)
    }
}

pub(crate) struct LogExport(Vec<Entry>);

impl LogExport {
    pub(crate) fn save(
        self,
        path: &Path,
        authorize: impl FnOnce() -> Result<(), AppError>,
    ) -> Result<u32, AppError> {
        let permission_denied = || AppError {
            field: Some("logExportDestination".into()),
            ..AppError::new(ErrorCode::PermissionDenied)
        };
        let parent = path
            .parent()
            .filter(|_| path.is_absolute())
            .ok_or_else(permission_denied)?;
        let mut file = tempfile::NamedTempFile::new_in(parent).map_err(|_| permission_denied())?;
        for entry in &self.0 {
            serde_json::to_writer(file.as_file_mut(), &entry.row())
                .map_err(|_| permission_denied())?;
            file.write_all(b"\n").map_err(|_| permission_denied())?;
        }
        file.as_file().sync_all().map_err(|_| permission_denied())?;
        authorize()?;
        file.persist(path).map_err(|_| permission_denied())?;
        Ok(self.0.len() as u32)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use flclash_contracts::records::{RecordFeed, RecordsFilters};

    fn page(cursor: Option<String>, limit: u16) -> RecordsQuery {
        RecordsQuery {
            feed: RecordFeed::Logs,
            filters: RecordsFilters::default(),
            sort: RecordsSort::Oldest,
            cursor,
            limit,
            include_rule_options: None,
        }
    }

    #[test]
    fn retained_captures_survive_new_rows_but_expire_at_the_limit() {
        let diagnostics = Diagnostics::default();
        for _ in 0..MAX_ROWS {
            diagnostics.record(Diagnostic::CoreStarting);
        }
        let first = diagnostics.page(page(None, 1)).unwrap();
        let saved = first.cursor.clone().unwrap();
        assert_eq!(first.completeness, FeedCompleteness::Complete);
        assert_eq!(first.rows[0], diagnostics.detail("log:1").unwrap());
        for _ in 0..2 {
            diagnostics.record(Diagnostic::CoreStopped);
        }
        let continued = diagnostics.page(page(Some(saved.clone()), 1)).unwrap();
        assert_eq!(continued.rows[0], diagnostics.detail("log:2").unwrap());
        assert_eq!(continued.completeness, FeedCompleteness::Complete);
        let latest = diagnostics.page(page(None, u16::MAX)).unwrap();
        assert_eq!(latest.rows.len(), MAX_PAGE_ROWS);
        assert_eq!(latest.completeness, FeedCompleteness::Partial);
        assert_eq!(latest.rows[0], diagnostics.detail("log:3").unwrap());
        for _ in 1..MAX_CAPTURES {
            diagnostics.page(page(None, 1)).unwrap();
        }
        assert_eq!(
            diagnostics
                .page(page(Some(saved), 1))
                .unwrap_err()
                .field
                .as_deref(),
            Some("cursor")
        );
        assert!(diagnostics.detail("log:1").is_err());
    }

    #[test]
    fn connection_diagnostics_distinguish_start_timeout_and_unconfirmed_exit() {
        let diagnostics = Diagnostics::default();
        for (code, field) in [
            (ErrorCode::NetworkUnavailable, "startDeadline"),
            (ErrorCode::NetworkUnavailable, "processExitUnconfirmed"),
            (ErrorCode::ValidationFailed, "startDeadline"),
        ] {
            diagnostics.record(Diagnostic::from(RuntimePhase::Failed {
                error: AppError {
                    field: Some(field.into()),
                    ..AppError::new(code)
                },
            }));
        }
        let rows = diagnostics.page(page(None, 10)).unwrap().rows;
        let messages = rows
            .iter()
            .map(|row| match row {
                RecordRow::Log {
                    redacted_message,
                    level: LogLevel::Error,
                    ..
                } => redacted_message.as_str(),
                _ => panic!("expected an error log"),
            })
            .collect::<Vec<_>>();
        assert_eq!(
            messages,
            [
                "连接启动超时 (network_unavailable)",
                "旧代理核心尚未确认退出 (network_unavailable)",
                "内核运行失败 (validation_failed)",
            ]
        );
    }

    #[test]
    fn export_and_feed_use_the_same_half_open_time_range_and_redaction() {
        let diagnostics = Diagnostics::default();
        let range = RecordRange {
            from: "2026-11-30T10:00:00+08:00".into(),
            until: "2026-11-30T02:00:01Z".into(),
        };
        let parsed = parse_range(&range).unwrap();
        let event = Diagnostic::from(RuntimePhase::Failed {
            error: AppError {
                field: Some("https://hidden.invalid/?token=fixture".into()),
                profile_id: Some(flclash_contracts::model::ProfileId("123456".into())),
                ..AppError::new(ErrorCode::NetworkUnavailable)
            },
        });
        {
            let mut journal = diagnostics.0.lock().unwrap();
            journal.record(parsed.end, Diagnostic::CoreRunning);
            journal.record(parsed.start, event);
        }
        let mut query = page(None, 100);
        query.filters.range = Some(range.clone());
        let expected = diagnostics.page(query).unwrap().rows;
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("export.jsonl");
        std::fs::write(&path, "original").unwrap();
        let error = diagnostics
            .export(&range)
            .unwrap()
            .save(&path, || Err(AppError::new(ErrorCode::StaleSession)))
            .unwrap_err();
        assert_eq!(error.code, ErrorCode::StaleSession);
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "original");
        assert_eq!(std::fs::read_dir(directory.path()).unwrap().count(), 1);
        assert_eq!(
            diagnostics
                .export(&range)
                .unwrap()
                .save(&path, || Ok(()))
                .unwrap(),
            1
        );
        let file = std::fs::read_to_string(&path).unwrap();
        assert!(!file.contains("hidden.invalid"));
        assert!(!file.contains("123456"));
        let rows = file
            .lines()
            .map(|line| serde_json::from_str::<RecordRow>(line).unwrap())
            .collect::<Vec<_>>();
        assert_eq!(rows, expected);
        assert!(
            matches!(&rows[0], RecordRow::Log { redacted_message, level: LogLevel::Error, .. }
            if redacted_message == "内核运行失败 (network_unavailable)")
        );
    }
}
