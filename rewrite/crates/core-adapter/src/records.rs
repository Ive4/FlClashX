use crate::{CoreRpc, RpcError};
use flclash_contracts::{
    model::{AppError, ByteCount, ErrorCode, ProfileId, ProfileRevision},
    records::{
        ConnectionDiagnostic, ConnectionNetwork, FeedCompleteness, RecordFeed, RecordRouteHop,
        RecordRow, RecordsFilters, RecordsPage, RecordsQuery, RecordsSort,
    },
    runtime::{ActiveConfig, CoreSnapshot, CoreStatus},
    wire::{RecordAction, RecordWriteReply},
};
use serde::Deserialize;
use serde_json::Value;
use std::{
    borrow::Cow,
    collections::{BTreeSet, HashSet},
    hash::{DefaultHasher, Hash, Hasher},
    net::{IpAddr, SocketAddr},
    str::FromStr,
    sync::atomic::{AtomicU64, Ordering},
};

const MAX_PAGE_ROWS: usize = 100;
const MAX_RECENT_ROWS: usize = 256;
static NEXT_CAPTURE: AtomicU64 = AtomicU64::new(0);

/// Record RPCs on the host's applied configuration. The host owns the lease
/// check and serializes mutations with activation.
pub struct CoreRecords<'a> {
    rpc: &'a dyn CoreRpc,
    config: &'a ActiveConfig,
}

impl<'a> CoreRecords<'a> {
    pub fn new(rpc: &'a dyn CoreRpc, config: &'a ActiveConfig) -> Self {
        Self { rpc, config }
    }

    pub async fn capture_active(&self) -> Result<RecordSnapshot, AppError> {
        self.capture(RecordFeed::Active, "getConnections").await
    }

    pub async fn capture_recent(&self) -> Result<RecordSnapshot, AppError> {
        self.capture(RecordFeed::Recent, "getRecentConnections")
            .await
    }

    pub async fn capture_dns(&self) -> Result<RecordSnapshot, AppError> {
        let (revision, reply) = self
            .call_current("getDnsCacheObservations", serde_json::json!({"includeCacheMetadata":true}))
            .await?;
        Ok(RecordSnapshot::decode_dns(revision.clone(), reply)?)
    }

    async fn capture(
        &self,
        feed: RecordFeed,
        method: &'static str,
    ) -> Result<RecordSnapshot, AppError> {
        let (revision, reply) = self.call_current(method, Value::Null).await?;
        Ok(RecordSnapshot::decode(
            revision.clone(),
            feed,
            reply,
            &self.config.active_source_ids,
        )?)
    }

    pub async fn apply_action(&self, action: RecordAction) -> Result<RecordWriteReply, AppError> {
        let (method, arguments, receipt) = match action {
            RecordAction::Close { id } => (
                "closeConnection",
                Value::String(id.clone()),
                RecordWriteReply::Closed { id },
            ),
            RecordAction::CloseAll {} => (
                "closeConnections",
                Value::Null,
                RecordWriteReply::ClosedAll {},
            ),
            RecordAction::ClearDns {} => (
                "clearDnsCache",
                Value::Null,
                RecordWriteReply::DnsCleared {},
            ),
            RecordAction::ExportLogs { .. } => {
                return Err(AppError::new(ErrorCode::UnsupportedConfig));
            }
        };
        let (_, reply) = self.call_current(method, arguments).await?;
        match reply.as_bool() {
            Some(true) => Ok(receipt),
            Some(false) => Err(AppError {
                field: matches!(receipt, RecordWriteReply::Closed { .. }).then(|| "id".into()),
                ..AppError::new(ErrorCode::ValidationFailed)
            }),
            None => Err(RpcError::Protocol.into()),
        }
    }

    async fn call_current(
        &self,
        method: &'static str,
        arguments: Value,
    ) -> Result<(&ProfileRevision, Value), AppError> {
        let expected = self
            .config
            .running_revision
            .as_ref()
            .ok_or_else(|| AppError::new(ErrorCode::StaleSession))?;
        self.check_revision(expected).await?;
        let reply = self.rpc.call(method, arguments).await?;
        self.check_revision(expected).await?;
        Ok((expected, reply))
    }

    async fn check_revision(&self, expected: &ProfileRevision) -> Result<(), AppError> {
        let reply = self.rpc.call("getConfigSnapshot", Value::Null).await?;
        if reply.get("runningRevision").is_none() {
            return Err(RpcError::Protocol.into());
        }
        let snapshot: CoreSnapshot =
            serde_json::from_value(reply).map_err(|_| RpcError::Protocol)?;
        let running = snapshot
            .running_revision
            .as_ref()
            .ok_or_else(|| AppError::new(ErrorCode::StaleSession))?;
        if running != expected {
            return Err(AppError::new(ErrorCode::VersionConflict));
        }
        if snapshot.observation.status != CoreStatus::Ready {
            return Err(AppError::new(ErrorCode::StaleSession));
        }
        Ok(())
    }
}

/// A capture of one feed for paging and detail lookup.
#[derive(Debug)]
pub struct RecordSnapshot {
    id: u64,
    revision: ProfileRevision,
    feed: RecordFeed,
    upload_total: ByteCount,
    download_total: ByteCount,
    rows: Vec<CapturedRecord>,
    completeness: FeedCompleteness,
}

impl RecordSnapshot {
    fn decode(
        revision: ProfileRevision,
        feed: RecordFeed,
        reply: Value,
        sources: &[ProfileId],
    ) -> Result<Self, RpcError> {
        let reply: ConnectionsReply =
            serde_json::from_value(reply).map_err(|_| RpcError::Protocol)?;
        let mut ids = HashSet::with_capacity(reply.connections.len());
        if reply
            .connections
            .iter()
            .any(|row| !ids.insert(row.id.as_str()))
        {
            return Err(RpcError::Protocol);
        }
        let mut rows = Vec::with_capacity(reply.connections.len());
        let mut completeness = FeedCompleteness::Complete;
        for tracker in reply.connections {
            if let Some(row) = CapturedConnection::from_tracker(tracker, sources)? {
                rows.push(CapturedRecord::Connection(row));
            } else {
                completeness = FeedCompleteness::Partial;
            }
        }
        sort_by_time(&mut rows);
        Ok(Self {
            id: NEXT_CAPTURE.fetch_add(1, Ordering::Relaxed),
            revision,
            feed,
            upload_total: ByteCount(reply.upload_total.to_string()),
            download_total: ByteCount(reply.download_total.to_string()),
            rows,
            completeness,
        })
    }

    fn decode_dns(revision: ProfileRevision, reply: Value) -> Result<Self, RpcError> {
        let DnsCacheObservations {
            observed_at,
            entries,
        } = serde_json::from_value(reply).map_err(|_| RpcError::Protocol)?;
        let observed = parse_timestamp(&observed_at).ok_or(RpcError::Protocol)?;
        let id = NEXT_CAPTURE.fetch_add(1, Ordering::Relaxed);
        let mut rows = Vec::with_capacity(entries.len());
        let mut present = HashSet::new();
        for DnsCacheEntry {
            domain,
            mut answers,
            upstream,
            ttl_seconds,
        } in entries
        {
            let domain = domain.trim_end_matches('.').to_ascii_lowercase();
            if domain.is_empty() {
                continue;
            }
            answers.sort_unstable();
            answers.dedup();
            let upstream = upstream.filter(|value| !value.trim().is_empty());
            if !present.insert((domain.clone(), answers.clone(), upstream.clone())) {
                continue;
            }
            rows.push(CapturedRecord::Dns {
                id: format!("dns:{id:x}:{:x}", rows.len()),
                observed,
                observed_at: observed_at.clone(),
                domain,
                answers,
                upstream,
                ttl_seconds,
            });
        }
        Ok(Self {
            id,
            revision,
            feed: RecordFeed::Dns,
            upload_total: ByteCount("0".into()),
            download_total: ByteCount("0".into()),
            rows,
            completeness: FeedCompleteness::Partial,
        })
    }

    pub fn revision(&self) -> &ProfileRevision {
        &self.revision
    }

    pub fn feed(&self) -> RecordFeed {
        self.feed
    }

    pub fn include_prior_recent(&mut self, prior: &Self) {
        debug_assert_eq!(self.feed, RecordFeed::Recent);
        debug_assert_eq!(prior.feed, RecordFeed::Recent);
        let current_ids: HashSet<_> = self.rows.iter().map(CapturedRecord::id).collect();
        let older: Vec<_> = prior
            .rows
            .iter()
            .filter(|row| !current_ids.contains(row.id()))
            .cloned()
            .collect();
        self.rows.extend(older);
        sort_by_time(&mut self.rows);
        self.rows.drain(..self.rows.len().saturating_sub(MAX_RECENT_ROWS));
        if prior.completeness != FeedCompleteness::Complete {
            self.completeness = FeedCompleteness::Partial;
        }
    }

    pub fn owns_cursor(&self, cursor: &str) -> bool {
        cursor
            .split_once(':')
            .and_then(|(id, _)| u64::from_str_radix(id, 16).ok())
            == Some(self.id)
    }

    pub fn upload_total(&self) -> &ByteCount {
        &self.upload_total
    }

    pub fn download_total(&self) -> &ByteCount {
        &self.download_total
    }

    pub fn detail(&self, id: &str) -> Option<RecordRow> {
        self.detail_with_network(id, false).map(|(row, _)| row)
    }

    pub fn detail_with_network(
        &self,
        id: &str,
        include_network: bool,
    ) -> Option<(RecordRow, Option<ConnectionNetwork>)> {
        self.rows.iter().find(|row| row.id() == id).map(|row| {
            let network = match row {
                CapturedRecord::Connection(connection) if include_network => connection.network,
                _ => None,
            };
            (row.project(self.feed == RecordFeed::Active), network)
        })
    }

    pub fn page(&self, query: &RecordsQuery) -> Result<RecordsPage, AppError> {
        if query.feed != self.feed {
            return Err(AppError {
                field: Some("feed".into()),
                ..AppError::new(ErrorCode::UnsupportedConfig)
            });
        }
        if query.limit == 0 {
            return Err(invalid("limit"));
        }
        let filters = PageFilters::new(&query.filters)?;
        let newest = query.sort == RecordsSort::Newest;
        let mut hasher = DefaultHasher::new();
        (newest, &filters).hash(&mut hasher);
        let prefix = format!("{:x}:{:016x}:", self.id, hasher.finish());
        let len = self.rows.len();
        let start = match query.cursor.as_deref() {
            None => 0,
            Some(cursor) => cursor
                .strip_prefix(&prefix)
                .and_then(parse_digits::<usize>)
                .filter(|&offset| offset < len)
                .ok_or_else(|| invalid("cursor"))?,
        };
        let mut matching = (start..len).filter_map(|offset| {
            let index = if newest { len - 1 - offset } else { offset };
            let row = &self.rows[index];
            filters.matches(row).then_some((offset, row))
        });
        let rows = matching
            .by_ref()
            .take(usize::from(query.limit).min(MAX_PAGE_ROWS))
            .map(|(_, row)| row.project(self.feed == RecordFeed::Active))
            .collect();
        let cursor = matching
            .next()
            .map(|(offset, _)| format!("{prefix}{offset}"));
        Ok(RecordsPage {
            cursor,
            rows,
            completeness: self.completeness,
            rule_options: (query.include_rule_options == Some(true)).then(|| self.rule_options()),
        })
    }

    fn rule_options(&self) -> Vec<String> {
        self.rows
            .iter()
            .filter_map(|row| match row {
                CapturedRecord::Connection(row) => row.rule_label(),
                CapturedRecord::Dns { .. } => None,
            })
            .collect::<BTreeSet<_>>()
            .into_iter()
            .map(Cow::into_owned)
            .collect()
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct DnsCacheObservations {
    observed_at: String,
    entries: Vec<DnsCacheEntry>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct DnsCacheEntry {
    domain: String,
    answers: Vec<IpAddr>,
    upstream: Option<String>,
    ttl_seconds: Option<u32>,
}

fn sort_by_time(rows: &mut [CapturedRecord]) {
    rows.sort_unstable_by(|a, b| {
        a.observed()
            .cmp(&b.observed())
            .then_with(|| a.id().cmp(b.id()))
    });
}

#[derive(Clone, Debug)]
enum CapturedRecord {
    Connection(CapturedConnection),
    Dns {
        id: String,
        observed: Timestamp,
        observed_at: String,
        domain: String,
        answers: Vec<IpAddr>,
        upstream: Option<String>,
        ttl_seconds: Option<u32>,
    },
}

impl CapturedRecord {
    fn id(&self) -> &str {
        match self {
            Self::Connection(row) => &row.id,
            Self::Dns { id, .. } => id,
        }
    }

    fn observed(&self) -> Timestamp {
        match self {
            Self::Connection(row) => row.started,
            Self::Dns { observed, .. } => *observed,
        }
    }

    fn project(&self, active: bool) -> RecordRow {
        match self {
            Self::Connection(row) => row.project(active),
            Self::Dns {
                id,
                observed_at,
                domain,
                answers,
                upstream,
                ttl_seconds,
                ..
            } => RecordRow::Dns {
                id: id.clone(),
                observed_at: observed_at.clone(),
                domain: domain.clone(),
                initiator: None,
                answers: answers.iter().map(ToString::to_string).collect(),
                upstream: upstream.clone(),
                ttl_seconds: *ttl_seconds,
            },
        }
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ConnectionsReply {
    upload_total: u64,
    download_total: u64,
    connections: Vec<Tracker>,
}

#[derive(Deserialize)]
struct Tracker {
    id: String,
    start: String,
    upload: u64,
    download: u64,
    #[serde(default)]
    chains: Vec<String>,
    rule: Option<String>,
    #[serde(rename = "rulePayload", alias = "rule-payload")]
    rule_payload: Option<String>,
    diagnostic: Option<Value>,
    metadata: TrackerMetadata,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct TrackerMetadata {
    host: String,
    #[serde(default)]
    network: Value,
    #[serde(rename = "destinationIP")]
    destination_ip: Option<IpAddr>,
    destination_port: String,
    process_path: Option<String>,
}

impl TrackerMetadata {
    fn network(&self) -> Option<ConnectionNetwork> {
        match self.network.as_str()? {
            "tcp" => Some(ConnectionNetwork::Tcp),
            "udp" => Some(ConnectionNetwork::Udp),
            _ => None,
        }
    }

    fn destination(&self) -> Result<Option<String>, RpcError> {
        let port = parse_digits::<u16>(&self.destination_port).ok_or(RpcError::Protocol)?;
        if self.host.trim().is_empty() {
            return Ok(self
                .destination_ip
                .map(|ip| SocketAddr::new(ip, port).to_string()));
        }
        Ok(Some(format!("{}:{port}", self.host)))
    }
}

#[derive(Clone, Debug)]
struct CapturedConnection {
    id: String,
    started: Timestamp,
    observed_at: String,
    destination: String,
    destination_ip: Option<IpAddr>,
    application_id: Option<String>,
    chains: Vec<RecordRouteHop>,
    rule: Option<String>,
    rule_payload: Option<String>,
    diagnostic: Option<ConnectionDiagnostic>,
    network: Option<ConnectionNetwork>,
    uploaded: ByteCount,
    downloaded: ByteCount,
}

impl CapturedConnection {
    fn rule_label(&self) -> Option<Cow<'_, str>> {
        let rule = self.rule.as_deref()?;
        Some(match &self.rule_payload {
            Some(payload) => Cow::Owned(format!("{rule}({payload})")),
            None => Cow::Borrowed(rule),
        })
    }

    fn from_tracker(tracker: Tracker, sources: &[ProfileId]) -> Result<Option<Self>, RpcError> {
        if tracker.id.trim().is_empty() {
            return Err(RpcError::Protocol);
        }
        let started = parse_timestamp(&tracker.start).ok_or(RpcError::Protocol)?;
        let Some(destination) = tracker.metadata.destination()? else {
            return Ok(None);
        };
        Ok(Some(Self {
            id: tracker.id,
            started,
            observed_at: tracker.start,
            destination,
            destination_ip: tracker.metadata.destination_ip,
            network: tracker.metadata.network(),
            application_id: tracker
                .metadata
                .process_path
                .filter(|path| !path.trim().is_empty()),
            chains: tracker
                .chains
                .into_iter()
                .filter(|name| !name.trim().is_empty())
                .map(|name| route_hop(name, sources))
                .collect(),
            rule: tracker
                .rule
                .filter(|rule| !rule.trim().is_empty())
                .map(|rule| match rule.as_str() {
                    "Match" => "MATCH".into(),
                    _ => rule,
                }),
            rule_payload: tracker
                .rule_payload
                .filter(|payload| !payload.trim().is_empty()),
            diagnostic: tracker.diagnostic.and_then(|value| {
                let mut diagnostic: ConnectionDiagnostic = serde_json::from_value(value).ok()?;
                diagnostic.policy = diagnostic.policy.map(|name| route_hop(name, sources).name);
                diagnostic.outbound = diagnostic
                    .outbound
                    .map(|name| route_hop(name, sources).name);
                Some(diagnostic)
            }),
            uploaded: ByteCount(tracker.upload.to_string()),
            downloaded: ByteCount(tracker.download.to_string()),
        }))
    }

    fn project(&self, active: bool) -> RecordRow {
        RecordRow::Connection {
            id: self.id.clone(),
            observed_at: self.observed_at.clone(),
            destination: self.destination.clone(),
            application_id: self.application_id.clone(),
            // Tracker chain labels lack the group and source identity a NodeRef needs.
            node: None,
            chains: self.chains.clone(),
            rule: self.rule.clone(),
            rule_payload: self.rule_payload.clone(),
            diagnostic: self.diagnostic.clone(),
            active,
            uploaded: self.uploaded.clone(),
            downloaded: self.downloaded.clone(),
        }
    }
}

fn route_hop(name: String, sources: &[ProfileId]) -> RecordRouteHop {
    if let Some((id, label)) = name
        .strip_prefix("flclash-")
        .and_then(|name| name.split_once('-'))
        && !label.is_empty()
        && let Some(source_id) = sources.iter().find(|source| source.0 == id)
    {
        return RecordRouteHop {
            name: label.into(),
            source_id: Some(source_id.clone()),
        };
    }
    RecordRouteHop {
        name,
        source_id: None,
    }
}

#[derive(Hash)]
struct PageFilters<'a> {
    search: Option<String>,
    application_id: Option<&'a str>,
    outbound: Option<&'a str>,
    rules: BTreeSet<&'a str>,
    network: Option<ConnectionNetwork>,
    range: Option<(Timestamp, Timestamp)>,
}

impl<'a> PageFilters<'a> {
    fn new(filters: &'a RecordsFilters) -> Result<Self, AppError> {
        let range = if let Some(range) = &filters.range {
            let from = parse_timestamp(&range.from).ok_or_else(|| invalid("range"))?;
            let until = parse_timestamp(&range.until).ok_or_else(|| invalid("range"))?;
            if from > until {
                return Err(invalid("range"));
            }
            Some((from, until))
        } else {
            None
        };
        Ok(Self {
            search: filters
                .search
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_lowercase),
            application_id: filters.application_id.as_deref(),
            outbound: filters
                .outbound
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty()),
            rules: filters.rules.iter().map(String::as_str).collect(),
            network: filters.network,
            range,
        })
    }

    fn matches(&self, row: &CapturedRecord) -> bool {
        if self
            .range
            .is_some_and(|(from, until)| !(from <= row.observed() && row.observed() < until))
        {
            return false;
        }
        match row {
            CapturedRecord::Connection(row) => {
                self.application_id
                    .is_none_or(|id| row.application_id.as_deref() == Some(id))
                    && self
                        .outbound
                        .is_none_or(|name| row.chains.first().is_some_and(|hop| hop.name == name))
                    && (self.rules.is_empty()
                        || row.rule_label().is_some_and(|label| self.rules.contains(label.as_ref())))
                    && self
                        .network
                        .is_none_or(|network| row.network == Some(network))
                    && self.search.as_deref().is_none_or(|text| {
                        row.id.contains(text)
                            || row.destination.to_lowercase().contains(text)
                            || row
                                .destination_ip
                                .is_some_and(|ip| ip.to_string().contains(text))
                            || row
                                .application_id
                                .as_ref()
                                .is_some_and(|id| id.to_lowercase().contains(text))
                            || row
                                .chains
                                .iter()
                                .any(|hop| hop.name.to_lowercase().contains(text))
                            || row
                                .rule
                                .as_ref()
                                .is_some_and(|rule| rule.to_lowercase().contains(text))
                            || row
                                .rule_payload
                                .as_ref()
                                .is_some_and(|payload| payload.to_lowercase().contains(text))
                    })
            }
            CapturedRecord::Dns {
                domain, answers, upstream, ..
            } => {
                self.application_id.is_none()
                    && self.outbound.is_none()
                    && self.rules.is_empty()
                    && self.network.is_none()
                    && self.search.as_deref().is_none_or(|text| {
                        domain.contains(text)
                            || answers.iter().any(|ip| ip.to_string().contains(text))
                            || upstream.as_ref().is_some_and(|source| source.to_lowercase().contains(text))
                    })
            }
        }
    }
}

type Timestamp = (i64, u32);

fn parse_timestamp(value: &str) -> Option<Timestamp> {
    let (local, offset) = if let Some(local) = value.strip_suffix(['Z', 'z']) {
        (local, 0)
    } else {
        let (local, zone) = value.split_at_checked(value.len().checked_sub(6)?)?;
        let [sign @ (b'+' | b'-'), _, _, b':', _, _] = zone.as_bytes() else {
            return None;
        };
        let hour: i64 = parse_digits(&zone[1..3])?;
        let minute: i64 = parse_digits(&zone[4..])?;
        if hour > 23 || minute > 59 {
            return None;
        }
        let offset = hour * 3600 + minute * 60;
        (local, if *sign == b'+' { offset } else { -offset })
    };
    let (whole, fraction) = local.split_at_checked(19)?;
    let nanos = if fraction.is_empty() {
        0
    } else {
        let digits = fraction.strip_prefix('.')?;
        if !(1..=9).contains(&digits.len()) {
            return None;
        }
        parse_digits::<u32>(digits)? * 10_u32.pow(9 - digits.len() as u32)
    };
    Some((parse_whole_seconds(whole)? - offset, nanos))
}

fn parse_whole_seconds(value: &str) -> Option<i64> {
    if !matches!(
        value.as_bytes(),
        [
            _,
            _,
            _,
            _,
            b'-',
            _,
            _,
            b'-',
            _,
            _,
            b'T' | b't',
            _,
            _,
            b':',
            _,
            _,
            b':',
            _,
            _
        ]
    ) {
        return None;
    }
    let year: i64 = parse_digits(&value[..4])?;
    let month = parse_digits::<usize>(&value[5..7])?.checked_sub(1)?;
    let day: i64 = parse_digits(&value[8..10])?;
    let hour: i64 = parse_digits(&value[11..13])?;
    let minute: i64 = parse_digits(&value[14..16])?;
    let second: i64 = parse_digits(&value[17..19])?;
    let leap = year % 4 == 0 && (year % 100 != 0 || year % 400 == 0);
    let month_days = [
        31,
        28 + i64::from(leap),
        31,
        30,
        31,
        30,
        31,
        31,
        30,
        31,
        30,
        31,
    ];
    if !(1..=*month_days.get(month)?).contains(&day) || hour > 23 || minute > 59 || second > 59 {
        return None;
    }
    let prior = year - 1;
    let days = 365 * prior + prior.div_euclid(4) - prior.div_euclid(100)
        + prior.div_euclid(400)
        + month_days[..month].iter().sum::<i64>()
        + day
        - 1;
    Some(days * 86400 + hour * 3600 + minute * 60 + second)
}

fn parse_digits<T: FromStr>(value: &str) -> Option<T> {
    value
        .bytes()
        .all(|byte| byte.is_ascii_digit())
        .then(|| value.parse().ok())
        .flatten()
}

fn invalid(field: &str) -> AppError {
    AppError {
        field: Some(field.into()),
        ..AppError::new(ErrorCode::ValidationFailed)
    }
}
