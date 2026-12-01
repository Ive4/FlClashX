use std::{
    collections::VecDeque,
    fs::{self, File, OpenOptions},
    io::{self, Read},
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
    time::Duration,
};

use async_trait::async_trait;
use flclash_contracts::{
    config::{ApplicationRoute, ApplicationRules, ConfigFormat, ConfigSource, ProfileInputs},
    model::{AppError, ErrorCode, ProfileId, ProfileRevision, RequestId},
    ports::TakeoverRequirements,
    records::{FeedCompleteness, RecordFeed, RecordsPage},
    runtime::{AppEvent, AppSnapshot, Capabilities, RuntimeDetail, RuntimePhase},
    wire::{
        NativeAction, NativeReply, ReadReply, ReadRequest, RecordAction, RecordQuery,
        RecordReadReply, RuntimeAction, RuntimeWriteReply, WriteAction, WriteReply, WriteRequest,
    },
};
use flclash_core_adapter::{
    nodes::CoreNodes,
    records::{ActiveConnectionSnapshot, CoreRecords},
};
use flclash_desktop_host::{
    BackgroundHost, BootConfig, DesktopHost, HostIntent, HostStateEvent, LeaseIdentity, LiveCore,
    ProcessTiming,
};
use tokio::sync::{Semaphore, broadcast, watch};

use crate::{
    AppCommandService,
    sidecar::{LeaseRpc, Sidecar},
};

const MAX_PROFILE_BYTES: u64 = 16 * 1024 * 1024;
const MAX_CAPTURES: usize = 4;
const REPLAY_LIMIT: usize = 512;

#[derive(Clone)]
pub struct DesktopService(Arc<Service>);

struct Service {
    host: DesktopHost,
    core: Arc<Sidecar>,
    captures: Mutex<VecDeque<Capture>>,
    writes: Mutex<VecDeque<WriteEntry>>,
    probes: Semaphore,
    _home_lock: File,
}

struct Capture {
    lease: LeaseIdentity,
    snapshot: ActiveConnectionSnapshot,
}

type WriteResult = Result<WriteReply, AppError>;

struct WriteEntry {
    id: RequestId,
    action: WriteAction,
    result: watch::Receiver<Option<WriteResult>>,
}

impl DesktopService {
    pub fn open(executable: PathBuf, home: PathBuf, safe_mode: bool) -> io::Result<Self> {
        fs::create_dir_all(&home)?;
        let home = home.canonicalize()?;
        let home_lock = OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(false)
            .open(home.join("host.lock"))?;
        home_lock.try_lock().map_err(io::Error::from)?;
        let primary = profile_inputs(&home, safe_mode)?;
        let runtime_home = home.join("core");
        fs::create_dir_all(&runtime_home)?;
        let core = Arc::new(Sidecar::new(executable, runtime_home));
        let host = DesktopHost::new(
            BootConfig {
                primary,
                last_known_good: None,
                safe_mode,
                takeover: TakeoverRequirements {
                    local_listener: true,
                    ..Default::default()
                },
                capabilities: Capabilities {
                    desktop_app_routes: false,
                    system_proxy: false,
                    tun: false,
                    managed_per_app_vpn: false,
                    android_package_lists: false,
                    qr_image_import: false,
                    qr_camera_import: false,
                    background_controls: false,
                },
            },
            core.clone(),
            core.clone(),
            core.clone(),
            core.clone(),
            ProcessTiming::default(),
        );
        Ok(Self(Arc::new(Service {
            host,
            core,
            captures: Mutex::default(),
            writes: Mutex::default(),
            probes: Semaphore::new(4),
            _home_lock: home_lock,
        })))
    }

    pub fn background(&self) -> BackgroundHost {
        BackgroundHost::new(self.0.host.clone())
    }

    pub fn events(&self) -> broadcast::Receiver<AppEvent> {
        self.0.host.subscribe().events
    }

    pub async fn shutdown(&self) -> Result<(), AppError> {
        let mut events = self.events();
        match self.0.host.request_new(HostIntent::Exit).await {
            Ok(_) => Ok(()),
            Err(error) => tokio::time::timeout(Duration::from_secs(8), async {
                while !self.0.host.is_closed() {
                    let _ = events.recv().await;
                }
            })
            .await
            .map_err(|_| error),
        }
    }
}

fn profile_inputs(home: &Path, safe_mode: bool) -> io::Result<ProfileInputs> {
    let revision = ProfileRevision("1".into());
    let mut sources = Vec::new();
    let file = (!safe_mode).then(|| File::open(home.join("profile.yaml")));
    match file {
        Some(Ok(file)) => {
            let mut content = String::new();
            file.take(MAX_PROFILE_BYTES + 1)
                .read_to_string(&mut content)?;
            if content.len() as u64 > MAX_PROFILE_BYTES {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    "profile.yaml exceeds 16 MiB",
                ));
            }
            sources.push(ConfigSource {
                id: ProfileId("1".into()),
                revision: revision.clone(),
                format: ConfigFormat::Yaml,
                content,
            });
        }
        Some(Err(error)) if error.kind() != io::ErrorKind::NotFound => return Err(error),
        _ => {}
    }
    Ok(ProfileInputs {
        base_revision: revision,
        enabled_ids: sources.iter().map(|source| source.id.clone()).collect(),
        sources,
        overrides: Default::default(),
        application_rules: ApplicationRules {
            default_route: ApplicationRoute::Profile {},
            rules: Vec::new(),
        },
    })
}

#[async_trait]
impl AppCommandService for DesktopService {
    async fn snapshot(&self) -> Result<AppSnapshot, AppError> {
        Ok(self.0.host.snapshot())
    }

    async fn read(&self, request: ReadRequest) -> Result<ReadReply, AppError> {
        match request {
            ReadRequest::Runtime { .. } => self.0.runtime().await,
            ReadRequest::Records { query } => self.0.records(query).await,
            _ => Err(AppError::new(ErrorCode::UnsupportedConfig)),
        }
    }

    async fn write(&self, request: WriteRequest) -> WriteResult {
        let action = &request.action;
        if !matches!(
            action,
            WriteAction::Runtime {
                action: RuntimeAction::SetConnection { .. }
                    | RuntimeAction::SelectNode { .. }
                    | RuntimeAction::TestDelay { .. }
            } | WriteAction::Native {
                action: NativeAction::Exit {}
            } | WriteAction::Records {
                action: RecordAction::Close { .. }
                    | RecordAction::CloseAll {}
                    | RecordAction::ClearDns {}
            }
        ) {
            return Err(AppError::new(ErrorCode::UnsupportedConfig));
        }
        let mut reply = {
            let mut writes = self.0.writes.lock().unwrap();
            if let Some(entry) = writes.iter().find(|entry| entry.id == request.request_id) {
                if &entry.action != action {
                    return Err(AppError::new(ErrorCode::ValidationFailed));
                }
                entry.result.clone()
            } else {
                if writes.len() >= REPLAY_LIMIT {
                    let first_finished = writes
                        .iter()
                        .position(|entry| entry.result.borrow().is_some())
                        .ok_or_else(|| AppError::from(flclash_core_adapter::RpcError::Transport))?;
                    writes.remove(first_finished);
                }
                let service = self.0.clone();
                let intent = match action {
                    WriteAction::Runtime {
                        action: RuntimeAction::SetConnection { running: true },
                    } => Some(HostIntent::Start),
                    WriteAction::Runtime {
                        action: RuntimeAction::SetConnection { running: false },
                    } => Some(HostIntent::Stop),
                    WriteAction::Native {
                        action: NativeAction::Exit {},
                    } => Some(HostIntent::Exit),
                    _ => None,
                };
                let connection = intent
                    .map(|intent| {
                        service.host.admit_fenced(
                            &service.host.request_fence(),
                            request.request_id.clone(),
                            intent,
                        )
                    })
                    .transpose()?;
                let (sender, receiver) = watch::channel(None);
                writes.push_back(WriteEntry {
                    id: request.request_id,
                    action: action.clone(),
                    result: receiver.clone(),
                });
                let live = service.host.live_core();
                tokio::spawn(async move {
                    let result = match connection {
                        Some(connection) => connection.await.map(|receipt| {
                            let receipt = receipt.into_bridge_receipt();
                            if intent == Some(HostIntent::Exit) {
                                WriteReply::Native {
                                    reply: NativeReply::Ack { receipt },
                                }
                            } else {
                                WriteReply::Runtime {
                                    reply: RuntimeWriteReply::Host { receipt },
                                }
                            }
                        }),
                        None => match live {
                            Ok(live) => service.write_core(&live, request.action).await,
                            Err(error) => Err(error),
                        },
                    };
                    let _ = sender.send(Some(result));
                });
                receiver
            }
        };
        reply
            .wait_for(Option::is_some)
            .await
            .map_err(|_| AppError::new(ErrorCode::StaleSession))?
            .clone()
            .expect("write result")
    }
}

impl Service {
    async fn rpc(&self, live: &LiveCore) -> Result<LeaseRpc, AppError> {
        self.host.confirm_core(live, None)?;
        self.core.rpc(Some(live.lease.pid)).await
    }

    fn ensure_current(&self, live: &LiveCore, rpc: &LeaseRpc) -> Result<(), AppError> {
        if rpc.disconnected() {
            self.host
                .observe(HostStateEvent::CoreDisconnected(live.lease.clone()));
            return Err(AppError::new(ErrorCode::StaleSession));
        }
        self.host.confirm_core(live, None)?;
        Ok(())
    }

    async fn runtime(&self) -> Result<ReadReply, AppError> {
        let state = self.host.snapshot().state;
        if !matches!(state.phase, RuntimePhase::Running {}) {
            return Ok(ReadReply::Runtime {
                detail: RuntimeDetail {
                    state,
                    groups: Vec::new(),
                },
            });
        }
        let live = self.host.live_core()?;
        let _guard = self.core.mutations.lock().await;
        let rpc = self.rpc(&live).await?;
        let groups = CoreNodes::new(&rpc, &live.snapshot.state.config)
            .read_groups()
            .await;
        self.ensure_current(&live, &rpc)?;
        let groups = groups?;
        let current = self.host.confirm_core(&live, Some(&groups))?;
        Ok(ReadReply::Runtime {
            detail: RuntimeDetail {
                state: current.state.clone(),
                groups,
            },
        })
    }

    async fn records(&self, request: RecordQuery) -> Result<ReadReply, AppError> {
        if matches!(&request, RecordQuery::Page { query } if query.feed != RecordFeed::Active) {
            return Ok(ReadReply::Records {
                reply: RecordReadReply::Page {
                    page: RecordsPage {
                        cursor: None,
                        rows: Vec::new(),
                        completeness: FeedCompleteness::Unavailable,
                    },
                },
            });
        }
        let live = self.host.live_core()?;
        let _guard = self.core.mutations.lock().await;
        let rpc = self.rpc(&live).await?;
        let config = &live.snapshot.state.config;
        let revision = config.running_revision.as_ref().expect("running revision");
        let cached = {
            let mut captures = self.captures.lock().unwrap();
            captures.retain(|capture| {
                capture.lease == live.lease && capture.snapshot.revision() == revision
            });
            match &request {
                RecordQuery::Page { query } => query.cursor.as_ref().map(|cursor| {
                    captures
                        .iter()
                        .find(|capture| capture.snapshot.owns_cursor(cursor))
                        .ok_or_else(|| AppError {
                            field: Some("cursor".into()),
                            ..AppError::new(ErrorCode::ValidationFailed)
                        })?
                        .snapshot
                        .page(query)
                        .map(|page| RecordReadReply::Page { page })
                }),
                RecordQuery::Detail { .. } => None,
            }
        };
        let reply = match cached {
            Some(reply) => reply?,
            None => {
                let result = CoreRecords::new(&rpc, config).capture_active().await;
                self.ensure_current(&live, &rpc)?;
                let snapshot = result?;
                match request {
                    RecordQuery::Page { query } => {
                        let page = snapshot.page(&query)?;
                        let mut captures = self.captures.lock().unwrap();
                        if captures.len() == MAX_CAPTURES {
                            captures.pop_front();
                        }
                        captures.push_back(Capture {
                            lease: live.lease.clone(),
                            snapshot,
                        });
                        RecordReadReply::Page { page }
                    }
                    RecordQuery::Detail { id } => RecordReadReply::Detail {
                        row: snapshot
                            .detail(&id)
                            .ok_or_else(|| AppError::new(ErrorCode::ValidationFailed))?,
                    },
                }
            }
        };
        self.ensure_current(&live, &rpc)?;
        Ok(ReadReply::Records { reply })
    }

    async fn write_core(&self, live: &LiveCore, action: WriteAction) -> WriteResult {
        // Delay probes observe their original lease without holding up stop for a whole group.
        let _guard = if matches!(
            &action,
            WriteAction::Runtime {
                action: RuntimeAction::TestDelay { .. }
            }
        ) {
            None
        } else {
            Some(self.core.mutations.lock().await)
        };
        let rpc = self.rpc(live).await?;
        let config = &live.snapshot.state.config;
        let nodes = CoreNodes::new(&rpc, config);
        let reply = match action {
            WriteAction::Runtime {
                action: RuntimeAction::SelectNode { node },
            } => {
                let result = nodes.select_node(node).await;
                self.ensure_current(live, &rpc)?;
                let reply = result?;
                let groups = nodes.read_groups().await;
                self.ensure_current(live, &rpc)?;
                if let Ok(groups) = groups {
                    self.host.confirm_core(live, Some(&groups))?;
                }
                Ok(WriteReply::Runtime {
                    reply: RuntimeWriteReply::Core { reply },
                })
            }
            WriteAction::Runtime {
                action: RuntimeAction::TestDelay { target },
            } => {
                let _slot = self
                    .probes
                    .try_acquire()
                    .map_err(|_| AppError::from(flclash_core_adapter::RpcError::Transport))?;
                nodes
                    .test_delay(target)
                    .await
                    .map(|reply| WriteReply::Runtime {
                        reply: RuntimeWriteReply::Core { reply },
                    })
            }
            WriteAction::Records { action } => CoreRecords::new(&rpc, config)
                .apply_action(action)
                .await
                .map(|reply| WriteReply::Records { reply }),
            _ => Err(AppError::new(ErrorCode::UnsupportedConfig)),
        };
        self.ensure_current(live, &rpc)?;
        reply
    }
}
