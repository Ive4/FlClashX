use crate::{BackgroundHost, HostIntent, LeaseIdentity, RequestFence, WindowToken};
use flclash_contracts::{
    model::{Mode, RequestId},
    runtime::{NodeGroup, RuntimePhase},
    wire::RuntimeAction,
};
use std::sync::{Arc, Weak};
use uuid::Uuid;

mod hotkeys;
mod tray_menu;

#[cfg(all(feature = "native-controls", any(target_os = "macos", windows)))]
mod platform;

#[cfg(all(feature = "native-controls", any(target_os = "macos", windows)))]
pub use global_hotkey::{GlobalHotKeyEvent, HotKeyState};
pub use hotkeys::{ShortcutAction, ShortcutBinding, ShortcutFailure, ShortcutFailureReason};
#[cfg(all(feature = "native-controls", any(target_os = "macos", windows)))]
pub use platform::{NativeShortcuts, NativeTray, NativeTrayOptions, TrayLabels, TraySetupError};
#[cfg(all(feature = "native-controls", any(target_os = "macos", windows)))]
pub use tray_icon::Icon;

#[cfg(test)]
mod tests;

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum NativeCommand {
    ShowWindow,
    ToggleLightweight,
    Host(HostIntent),
    Runtime(RuntimeAction),
}

#[derive(Debug, PartialEq, Eq)]
enum InvocationSource {
    Tray,
    Shortcut,
}

/// Captured on the native event loop before scheduling work on another thread.
#[derive(Debug)]
pub struct NativeInvocation {
    window: WindowToken,
    fence: RequestFence,
    request_id: RequestId,
    command: NativeCommand,
    route: Weak<()>,
    node_lease: Option<LeaseIdentity>,
    source: InvocationSource,
}

impl NativeInvocation {
    fn new(
        context: &NativeContext,
        command: NativeCommand,
        route: &Arc<()>,
        source: InvocationSource,
    ) -> Self {
        let node_lease = match command {
            NativeCommand::Runtime(RuntimeAction::SelectNode { .. }) => context.lease.clone(),
            _ => None,
        };
        Self {
            window: context.window,
            fence: context.fence.clone(),
            request_id: RequestId(Uuid::new_v4()),
            command,
            route: Arc::downgrade(route),
            node_lease,
            source,
        }
    }

    pub fn command(&self) -> &NativeCommand {
        &self.command
    }

    pub fn window(&self) -> WindowToken {
        self.window
    }

    pub fn fence(&self) -> &RequestFence {
        &self.fence
    }

    pub fn request_id(&self) -> &RequestId {
        &self.request_id
    }

    /// Recheck before admitting a shell or runtime mutation.
    pub fn is_current(&self, background: &BackgroundHost) -> bool {
        self.matches(&background.desktop_host().native_context())
    }

    fn matches(&self, context: &NativeContext) -> bool {
        self.route.strong_count() != 0
            && self.window == context.window
            && self.fence == context.fence
            && !(self.is_shortcut() && context.safe_mode)
            && self
                .node_lease
                .as_ref()
                .is_none_or(|lease| context.is_running_lease(lease))
    }

    pub(crate) fn is_shortcut(&self) -> bool {
        self.source == InvocationSource::Shortcut
    }

    pub(crate) fn live_route(&self) -> Option<Arc<()>> {
        self.route.upgrade()
    }
}

#[cfg(all(feature = "native-controls", any(target_os = "macos", windows)))]
#[derive(Clone)]
pub struct NativeShortcutSource(Weak<BackgroundHost>);

#[cfg(all(feature = "native-controls", any(target_os = "macos", windows)))]
pub struct NativeShortcutEvent {
    id: u32,
    context: NativeContext,
}

#[cfg(all(feature = "native-controls", any(target_os = "macos", windows)))]
impl NativeShortcutSource {
    /// Capture in the native GlobalHotKeyEvent handler, before forwarding to the event loop.
    pub fn capture(
        &self,
        event: GlobalHotKeyEvent,
        confirmed_mode: Option<(&LeaseIdentity, Mode)>,
    ) -> Option<NativeShortcutEvent> {
        if event.state() != HotKeyState::Pressed {
            return None;
        }
        let background = self.0.upgrade()?;
        let mut context = background.desktop_host().native_context();
        if context.safe_mode {
            return None;
        }
        if let Some((lease, mode)) = confirmed_mode
            && context.is_running_lease(lease)
        {
            context.mode = mode;
        }
        Some(NativeShortcutEvent {
            id: event.id(),
            context,
        })
    }
}

#[cfg(all(feature = "native-controls", any(target_os = "macos", windows)))]
impl NativeShortcutEvent {
    fn resolve<R: hotkeys::ShortcutRegistrar>(
        self,
        registry: &hotkeys::Shortcuts<R>,
    ) -> Option<NativeInvocation> {
        registry.capture(self.id, &self.context)
    }
}

pub(crate) struct NativeContext {
    pub(crate) window: WindowToken,
    pub(crate) attached: bool,
    pub(crate) fence: RequestFence,
    pub(crate) phase: RuntimePhase,
    pub(crate) mode: Mode,
    pub(crate) lease: Option<LeaseIdentity>,
    pub(crate) safe_mode: bool,
}

impl NativeContext {
    fn confirmed_runtime<'a>(
        &self,
        (lease, mode, groups): ConfirmedTrayRuntime<'a>,
    ) -> Option<(Mode, &'a [NodeGroup])> {
        self.is_running_lease(lease).then_some((mode, groups))
    }

    fn is_running_lease(&self, lease: &LeaseIdentity) -> bool {
        self.phase == (RuntimePhase::Running {}) && self.lease.as_ref() == Some(lease)
    }

    fn connection_intent(&self) -> HostIntent {
        match self.phase {
            RuntimePhase::Running {}
            | RuntimePhase::Starting {}
            | RuntimePhase::AwaitingPermission { .. }
            | RuntimePhase::Suspended {} => HostIntent::Stop,
            RuntimePhase::Stopped {} | RuntimePhase::Stopping {} | RuntimePhase::Failed { .. } => {
                HostIntent::Start
            }
        }
    }
}

/// Confirmed mode and groups obtained from the given running Core lease.
pub type ConfirmedTrayRuntime<'a> = (&'a LeaseIdentity, Mode, &'a [NodeGroup]);
