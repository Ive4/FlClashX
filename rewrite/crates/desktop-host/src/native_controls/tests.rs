use crate::{
    AttachRequest, BackgroundHost, BootConfig, DesktopHost, HostIntent, LeaseIdentity,
    PermissionPort, ProcessHandle, ProcessLauncher, ProcessTiming, RequestFence,
    native_controls::{
        NativeCommand, NativeContext, ShortcutAction, ShortcutBinding, ShortcutFailureReason,
        hotkeys::{ShortcutRegistrar, Shortcuts},
        tray_menu::{TrayMenu, TrayView},
    },
    window::WindowSession,
};
use async_trait::async_trait;
use flclash_contracts::{
    config::{ApplyReceipt, ProfileInputs},
    model::{AppError, GroupRef, Mode, NodeRef, ProfileId, ProfileRevision, SessionId},
    ports::{CorePort, PreparedConfig, TakeoverIntent, TakeoverPort, TakeoverReport},
    runtime::{
        Capabilities, CoreSnapshot, IntentDisposition, NodeGroup, NodeSummary, RuntimePhase,
    },
    wire::RuntimeAction,
};
use std::{collections::BTreeMap, io, sync::Arc, time::Duration};
use uuid::Uuid;

fn context() -> NativeContext {
    NativeContext {
        window: WindowSession::default().token,
        attached: false,
        fence: RequestFence::initial(SessionId(Uuid::new_v4())),
        phase: RuntimePhase::Stopped {},
        mode: Mode::Rule,
        lease: None,
        safe_mode: false,
    }
}

fn group(source: &str, selected: bool) -> NodeGroup {
    let group = GroupRef {
        source_id: ProfileId(source.into()),
        name: "Group".into(),
    };
    let node = NodeRef {
        group: group.clone(),
        name: "Node".into(),
    };
    NodeGroup {
        group,
        nodes: vec![NodeSummary {
            node: node.clone(),
            delay_ms: None,
        }],
        selected: selected.then_some(node),
    }
}

#[test]
fn tray_uses_host_phase_and_confirmed_mode_and_selected_node() {
    let mut context = context();
    let stopped = TrayView::new(&context, None);
    assert_eq!(stopped.connection, HostIntent::Start);
    assert_eq!(stopped.mode, Mode::Rule);
    assert!(stopped.groups.is_empty());

    context.phase = RuntimePhase::Starting {};
    assert_eq!(TrayView::new(&context, None).connection, HostIntent::Stop);
    context.phase = RuntimePhase::Stopping {};
    assert_eq!(TrayView::new(&context, None).connection, HostIntent::Start);

    context.phase = RuntimePhase::Running {};
    let lease = LeaseIdentity {
        instance: Uuid::new_v4(),
        pid: 42,
    };
    context.lease = Some(lease.clone());
    let groups = [group("1", false), group("2", true)];
    let running = TrayView::new(&context, Some((&lease, Mode::Global, &groups)));
    assert_eq!(running.connection, HostIntent::Stop);
    assert_eq!(running.mode, Mode::Global);
    assert_eq!(running.groups[0].selected, None);
    assert_eq!(
        running.groups[1].selected.as_ref(),
        Some(&running.groups[1].nodes[0])
    );
    assert_ne!(running.groups[0].nodes[0], running.groups[1].nodes[0]);
    assert_eq!(
        running.groups[0].nodes[0].name,
        running.groups[1].nodes[0].name
    );

    context.lease.as_mut().unwrap().instance = Uuid::new_v4();
    let restarted = TrayView::new(&context, Some((&lease, Mode::Global, &groups)));
    assert_eq!(restarted.mode, Mode::Rule);
    assert!(restarted.groups.is_empty());
}

#[test]
fn tray_routes_keep_source_identity_and_retire_with_the_rendered_menu() {
    let mut context = context();
    context.phase = RuntimePhase::Running {};
    context.lease = Some(LeaseIdentity {
        instance: Uuid::new_v4(),
        pid: 42,
    });
    let first = group("1", false).nodes[0].node.clone();
    let second = group("2", true).nodes[0].node.clone();
    let mut old = TrayMenu::new(&context);
    let old_exit = old.bind(NativeCommand::Host(HostIntent::Exit));
    let old_mode = old.bind(NativeCommand::Runtime(RuntimeAction::SetMode {
        mode: Mode::Global,
    }));
    let old_node = old.bind(NativeCommand::Runtime(RuntimeAction::SelectNode {
        node: first,
    }));

    let queued = old.capture(&old_exit, &context).unwrap();
    assert_eq!(queued.window(), context.window);
    assert_eq!(queued.fence(), &context.fence);
    assert_eq!(queued.command(), &NativeCommand::Host(HostIntent::Exit));

    let mut replacement = TrayMenu::new(&context);
    let new_node = replacement.bind(NativeCommand::Runtime(RuntimeAction::SelectNode {
        node: second.clone(),
    }));
    let queued_node = replacement.capture(&new_node, &context).unwrap();
    assert_eq!(
        queued_node.command(),
        &NativeCommand::Runtime(RuntimeAction::SelectNode { node: second })
    );
    for retired in [&old_exit, &old_mode, &old_node] {
        assert!(replacement.capture(retired, &context).is_none());
    }
    drop(old);
    assert!(!queued.matches(&context));

    context.lease.as_mut().unwrap().instance = Uuid::new_v4();
    assert!(!queued_node.matches(&context));
    assert!(replacement.capture(&new_node, &context).is_none());
    context.window = WindowSession::default().token;
    assert!(replacement.capture(&new_node, &context).is_none());
}

#[derive(Default)]
struct FakeRegistrar {
    next: u32,
    active: BTreeMap<u32, String>,
    calls: usize,
    failed_unregister: Option<u32>,
}

impl ShortcutRegistrar for FakeRegistrar {
    type Chord = String;

    fn parse(text: &str) -> Result<Self::Chord, ShortcutFailureReason> {
        Ok(text.to_ascii_lowercase())
    }

    fn register(&mut self, chord: &Self::Chord) -> Result<u32, ShortcutFailureReason> {
        self.calls += 1;
        if chord == "ctrl+x" {
            return Err(ShortcutFailureReason::Conflict);
        }
        self.next += 1;
        self.active.insert(self.next, chord.clone());
        Ok(self.next)
    }

    fn unregister(&mut self, id: u32, _: &Self::Chord) -> Result<(), String> {
        if self.failed_unregister == Some(id) {
            return Err("backend refused to release".into());
        }
        assert!(self.active.remove(&id).is_some());
        Ok(())
    }
}

fn binding(id: u32, accelerator: &str, action: ShortcutAction) -> ShortcutBinding {
    ShortcutBinding {
        id,
        accelerator: accelerator.into(),
        action,
    }
}

#[test]
fn shortcut_failure_leaves_unchanged_bindings_registered_and_remaps_retire_old_callbacks() {
    let context = context();
    let mut shortcuts = Shortcuts::new(FakeRegistrar::default());
    let first = binding(10, "Ctrl+A", ShortcutAction::ToggleConnection);
    let rejected = binding(20, "Ctrl+X", ShortcutAction::ShowWindow);
    let failures = shortcuts.configure(&context, &[first.clone(), rejected]);
    assert_eq!(failures.len(), 1);
    assert_eq!(failures[0].id, 20);
    assert_eq!(failures[0].reason, ShortcutFailureReason::Conflict);

    let queued = shortcuts.capture(1, &context).unwrap();
    assert_eq!(queued.command(), &NativeCommand::Host(HostIntent::Start));
    assert_eq!(queued.window(), context.window);
    let same = binding(10, "ctrl+a", ShortcutAction::ToggleConnection);
    assert!(shortcuts.configure(&context, &[same]).is_empty());
    assert_eq!(shortcuts.registrar.calls, 2);
    assert!(queued.matches(&context));

    let remapped = binding(10, "Ctrl+A", ShortcutAction::Exit);
    assert!(shortcuts.configure(&context, &[remapped]).is_empty());
    assert!(shortcuts.capture(1, &context).is_none());
    assert_eq!(
        shortcuts.capture(2, &context).unwrap().command(),
        &NativeCommand::Host(HostIntent::Exit)
    );
    assert!(!queued.matches(&context));
}

#[test]
fn retiring_a_previous_shortcut_keeps_the_candidate_registered() {
    let context = context();
    let mut shortcuts = Shortcuts::new(FakeRegistrar::default());
    let bindings = [
        binding(10, "Ctrl+A", ShortcutAction::ToggleConnection),
        binding(20, "Ctrl+B", ShortcutAction::ToggleConnection),
    ];
    assert!(shortcuts.configure(&context, &bindings).is_empty());
    let old = shortcuts.capture(1, &context).unwrap();
    let new = shortcuts.capture(2, &context).unwrap();
    shortcuts.registrar.failed_unregister = Some(1);
    let failures = shortcuts.retain_registered(Some(20));
    assert_eq!(failures.len(), 1);
    assert!(matches!(
        failures[0].reason,
        ShortcutFailureReason::UnregisterFailed(_)
    ));
    assert!(!old.matches(&context));
    assert!(shortcuts.capture(1, &context).is_none());
    assert!(new.matches(&context));

    shortcuts.registrar.failed_unregister = None;
    assert!(shortcuts.retain_registered(Some(20)).is_empty());
    assert_eq!(
        shortcuts
            .registrar
            .active
            .keys()
            .copied()
            .collect::<Vec<_>>(),
        [2]
    );
    assert_eq!(shortcuts.registrar.calls, 2);
    assert!(new.matches(&context));
}

#[test]
fn shortcut_uses_the_window_at_press_time_and_releases_owned_bindings_in_safe_mode() {
    let mut context = context();
    let mut shortcuts = Shortcuts::new(FakeRegistrar::default());
    let bindings = [binding(2, "Ctrl+E", ShortcutAction::Exit)];
    assert!(shortcuts.configure(&context, &bindings).is_empty());
    let queued = shortcuts.capture(1, &context).unwrap();

    context.window = WindowSession::default().token;
    assert!(!queued.matches(&context));
    let current = shortcuts.capture(1, &context).unwrap();
    assert_eq!(current.window(), context.window);

    context.safe_mode = true;
    assert!(!current.matches(&context));
    assert!(shortcuts.capture(1, &context).is_none());
    assert!(shortcuts.configure(&context, &bindings).is_empty());
    assert!(shortcuts.registrar.active.is_empty());
    assert_eq!(shortcuts.registrar.calls, 1);
    assert!(current.live_route().is_none());
}

#[test]
fn shortcut_removal_failure_disables_dispatch_and_is_retried_on_close() {
    let context = context();
    let mut shortcuts = Shortcuts::new(FakeRegistrar::default());
    let bindings = [binding(3, "Ctrl+C", ShortcutAction::CycleMode)];
    assert!(shortcuts.configure(&context, &bindings).is_empty());
    let queued = shortcuts.capture(1, &context).unwrap();

    shortcuts.registrar.failed_unregister = Some(1);
    let failures = shortcuts.configure(&context, &[]);
    assert_eq!(failures.len(), 1);
    assert_eq!(failures[0].id, 3);
    assert!(matches!(
        failures[0].reason,
        ShortcutFailureReason::UnregisterFailed(_)
    ));
    assert!(shortcuts.capture(1, &context).is_none());
    assert!(!queued.matches(&context));

    shortcuts.registrar.failed_unregister = None;
    assert!(shortcuts.clear().is_empty());
    assert!(shortcuts.registrar.active.is_empty());
}

pub(super) fn background() -> BackgroundHost {
    let ports = Arc::new(UnavailablePorts);
    BackgroundHost::new(DesktopHost::new(
        BootConfig {
            primary: serde_json::from_str(include_str!("../../../../fixtures/v1/profiles.json"))
                .unwrap(),
            last_known_good: None,
            safe_mode: false,
            takeover: Default::default(),
            capabilities: Capabilities {
                desktop_app_routes: false,
                system_proxy: false,
                tun: false,
                tun_unavailable: None,
                managed_per_app_vpn: false,
                android_package_lists: false,
                qr_image_import: false,
                subscription_link_copy: false,
                subscription_qr_share: false,
                qr_camera_import: false,
                background_controls: true,
            },
        },
        ports.clone(),
        ports.clone(),
        ports.clone(),
        ports,
        ProcessTiming {
            poll_interval: Duration::from_millis(1),
            exit_timeout: Duration::from_millis(1),
        },
    ))
}

struct UnavailablePorts;

#[async_trait]
impl CorePort for UnavailablePorts {
    async fn prepare(&self, _: ProfileInputs) -> Result<PreparedConfig, AppError> {
        unreachable!("the fixture never launches Core")
    }

    async fn activate(
        &self,
        _: Option<ProfileRevision>,
        _: PreparedConfig,
    ) -> Result<ApplyReceipt, AppError> {
        unreachable!("the fixture never launches Core")
    }

    async fn snapshot(&self) -> Result<CoreSnapshot, AppError> {
        unreachable!("the fixture never launches Core")
    }
}

#[async_trait]
impl PermissionPort for UnavailablePorts {
    async fn authorize(&self, _: &TakeoverIntent) -> Result<(), AppError> {
        unreachable!("the fixture requests no takeover")
    }
}

#[async_trait]
impl TakeoverPort for UnavailablePorts {
    async fn reconcile(&self, _: TakeoverIntent) -> Result<TakeoverReport, AppError> {
        unreachable!("the fixture requests no takeover")
    }
}

#[async_trait]
impl ProcessLauncher for UnavailablePorts {
    async fn spawn(&self, _: &TakeoverIntent) -> io::Result<Box<dyn ProcessHandle>> {
        Err(io::Error::other("fixture Core unavailable"))
    }
}

#[tokio::test]
async fn host_rejects_a_retired_menu_exit_and_replays_a_retained_stop() {
    let background = background();
    let context = background.desktop_host().native_context();
    let mut old = TrayMenu::new(&context);
    let stop_id = old.bind(NativeCommand::Host(HostIntent::Stop));
    let exit_id = old.bind(NativeCommand::Host(HostIntent::Exit));
    let admitted = old.capture(&stop_id, &context).unwrap();
    let queued = old.capture(&exit_id, &context).unwrap();
    let original = background.native_action(&admitted).await.unwrap();
    assert_eq!(original.disposition, IntentDisposition::Coalesced);

    drop(old);
    let refused = background.native_action(&queued).await.unwrap();
    assert_eq!(refused.disposition, IntentDisposition::Superseded);
    assert_eq!(&refused.request_id, queued.request_id());
    assert_eq!(background.native_action(&admitted).await.unwrap(), original);
    background
        .attach(AttachRequest {
            expected: context.window,
            client_id: Uuid::new_v4(),
        })
        .unwrap();
    assert_eq!(background.native_action(&admitted).await.unwrap(), original);
}

#[tokio::test]
async fn host_rejects_a_queued_shortcut_after_entering_safe_mode() {
    let background = background();
    let context = background.desktop_host().native_context();
    let mut shortcuts = Shortcuts::new(FakeRegistrar::default());
    assert!(
        shortcuts
            .configure(
                &context,
                &[
                    binding(1, "Ctrl+E", ShortcutAction::Exit),
                    binding(2, "Ctrl+S", ShortcutAction::ToggleConnection),
                ]
            )
            .is_empty()
    );
    let queued = shortcuts.capture(1, &context).unwrap();
    let start = shortcuts.capture(2, &context).unwrap();
    let error = background.native_action(&start).await.unwrap_err();
    assert_eq!(error.field.as_deref(), Some("coreStart"));
    assert!(background.desktop_host().is_safe_mode());

    let refused = background.native_action(&queued).await.unwrap();
    assert_eq!(refused.disposition, IntentDisposition::Superseded);
    assert_eq!(background.native_action(&start).await.unwrap_err(), error);
    background
        .attach(AttachRequest {
            expected: context.window,
            client_id: Uuid::new_v4(),
        })
        .unwrap();
}

#[cfg(all(feature = "native-controls", any(target_os = "macos", windows)))]
#[tokio::test]
async fn queued_os_event_cannot_adopt_a_new_attachment() {
    use super::{GlobalHotKeyEvent, HotKeyState, NativeShortcuts};

    let background = background();
    let context = background.desktop_host().native_context();
    let native = NativeShortcuts::new(background.clone());
    let source = native.event_source();
    fn assert_callback_safe<T: Send + Sync>(_: &T) {}
    assert_callback_safe(&source);
    let mut shortcuts = Shortcuts::new(FakeRegistrar::default());
    assert!(
        shortcuts
            .configure(&context, &[binding(1, "Ctrl+E", ShortcutAction::Exit)])
            .is_empty()
    );
    let pressed = GlobalHotKeyEvent {
        id: 1,
        state: HotKeyState::Pressed,
    };
    let queued = source.capture(pressed, None).unwrap();

    let attached = background
        .attach(AttachRequest {
            expected: context.window,
            client_id: Uuid::new_v4(),
        })
        .unwrap();
    let stale = queued.resolve(&shortcuts).unwrap();
    assert_eq!(stale.window(), context.window);
    assert_eq!(
        background.native_action(&stale).await.unwrap().disposition,
        IntentDisposition::Superseded,
    );
    let fresh = source
        .capture(pressed, None)
        .unwrap()
        .resolve(&shortcuts)
        .unwrap();
    assert_eq!(fresh.window(), attached.window);
    assert_eq!(
        background.native_action(&fresh).await.unwrap().disposition,
        IntentDisposition::Applied,
    );
}
