use super::{
    ConfirmedTrayRuntime, InvocationSource, NativeCommand, NativeContext, NativeInvocation,
};
use crate::{HostIntent, LeaseIdentity, WindowToken};
use flclash_contracts::{
    model::{GroupRef, Mode, NodeRef},
    wire::RuntimeAction,
};
use std::{collections::HashMap, sync::Arc};
use uuid::Uuid;

#[derive(PartialEq, Eq)]
pub(super) struct TrayView {
    pub(super) connection: HostIntent,
    pub(super) mode: Mode,
    pub(super) attached: bool,
    pub(super) safe_mode: bool,
    pub(super) groups: Vec<TrayGroup>,
}

#[derive(PartialEq, Eq)]
pub(super) struct TrayGroup {
    pub(super) group: GroupRef,
    pub(super) selected: Option<NodeRef>,
    pub(super) nodes: Vec<NodeRef>,
}

impl TrayView {
    pub(super) fn new(context: &NativeContext, runtime: Option<ConfirmedTrayRuntime<'_>>) -> Self {
        let mut view = Self {
            connection: context.connection_intent(),
            mode: context.mode,
            attached: context.attached,
            safe_mode: context.safe_mode,
            groups: Vec::new(),
        };
        if let Some((mode, groups)) = runtime.and_then(|runtime| context.confirmed_runtime(runtime))
        {
            view.mode = mode;
            view.groups = groups
                .iter()
                .map(|group| TrayGroup {
                    group: group.group.clone(),
                    selected: group.selected.clone(),
                    nodes: group
                        .nodes
                        .iter()
                        .filter(|node| node.node.group == group.group)
                        .map(|node| node.node.clone())
                        .collect(),
                })
                .collect();
        }
        view
    }
}

pub(super) struct TrayMenu {
    window: WindowToken,
    lease: Option<LeaseIdentity>,
    generation: Uuid,
    route: Arc<()>,
    commands: HashMap<String, NativeCommand>,
}

impl TrayMenu {
    pub(super) fn new(context: &NativeContext) -> Self {
        Self {
            window: context.window,
            lease: context.lease.clone(),
            generation: Uuid::new_v4(),
            route: Arc::new(()),
            commands: HashMap::new(),
        }
    }

    pub(super) fn bind(&mut self, command: NativeCommand) -> String {
        let id = format!("flclash-host-{}-{}", self.generation, self.commands.len());
        self.commands.insert(id.clone(), command);
        id
    }

    #[cfg(all(feature = "native-controls", any(target_os = "macos", windows)))]
    pub(super) fn matches_context(&self, context: &NativeContext) -> bool {
        self.window == context.window && self.lease == context.lease
    }

    pub(super) fn capture(&self, id: &str, context: &NativeContext) -> Option<NativeInvocation> {
        if self.window != context.window {
            return None;
        }
        let command = self.commands.get(id)?;
        if matches!(
            command,
            NativeCommand::Runtime(RuntimeAction::SelectNode { .. })
        ) && !self
            .lease
            .as_ref()
            .is_some_and(|lease| context.is_running_lease(lease))
        {
            return None;
        }
        Some(NativeInvocation::new(
            context,
            command.clone(),
            &self.route,
            InvocationSource::Tray,
        ))
    }
}
