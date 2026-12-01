use super::{InvocationSource, NativeCommand, NativeContext, NativeInvocation};
use crate::HostIntent;
use flclash_contracts::{model::Mode, wire::RuntimeAction};
use std::{
    collections::{BTreeMap, btree_map::Entry},
    sync::Arc,
};

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum ShortcutAction {
    ShowWindow,
    ToggleLightweight,
    ToggleConnection,
    CycleMode,
    SetMode(Mode),
    Exit,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ShortcutBinding {
    pub id: u32,
    pub accelerator: String,
    pub action: ShortcutAction,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ShortcutFailure {
    pub id: u32,
    pub reason: ShortcutFailureReason,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum ShortcutFailureReason {
    DuplicateId,
    InvalidAccelerator(String),
    Conflict,
    RegisterFailed(String),
    UnregisterFailed(String),
}

pub(super) trait ShortcutRegistrar {
    type Chord: Eq;

    fn parse(text: &str) -> Result<Self::Chord, ShortcutFailureReason>;
    fn register(&mut self, chord: &Self::Chord) -> Result<u32, ShortcutFailureReason>;
    fn unregister(&mut self, id: u32, chord: &Self::Chord) -> Result<(), String>;
}

pub(super) struct Shortcuts<R: ShortcutRegistrar> {
    pub(super) registrar: R,
    bindings: BTreeMap<u32, Registered<R::Chord>>,
}

struct Registered<C> {
    chord: C,
    action: ShortcutAction,
    native_id: u32,
    route: Option<Arc<()>>,
}

impl<R: ShortcutRegistrar> Shortcuts<R> {
    pub(super) fn new(registrar: R) -> Self {
        Self {
            registrar,
            bindings: BTreeMap::new(),
        }
    }

    pub(super) fn configure(
        &mut self,
        context: &NativeContext,
        bindings: &[ShortcutBinding],
    ) -> Vec<ShortcutFailure> {
        if context.safe_mode {
            return self.clear();
        }

        let mut requested = BTreeMap::new();
        let mut failures = Vec::new();
        for binding in bindings {
            let outcome = match requested.entry(binding.id) {
                Entry::Occupied(_) => Err(ShortcutFailureReason::DuplicateId),
                Entry::Vacant(entry) => R::parse(&binding.accelerator).map(|chord| {
                    entry.insert((chord, binding.action.clone()));
                }),
            };
            if let Err(reason) = outcome {
                failures.push(ShortcutFailure {
                    id: binding.id,
                    reason,
                });
            }
        }
        failures.extend(self.remove_unwanted(|id, binding| {
            requested
                .get(&id)
                .is_some_and(|(chord, action)| chord == &binding.chord && action == &binding.action)
        }));

        for (id, (chord, action)) in requested {
            if self.bindings.contains_key(&id) {
                continue;
            }
            if self.bindings.values().any(|binding| binding.chord == chord) {
                failures.push(ShortcutFailure {
                    id,
                    reason: ShortcutFailureReason::Conflict,
                });
                continue;
            }
            match self.registrar.register(&chord) {
                Ok(native_id) => {
                    self.bindings.insert(
                        id,
                        Registered {
                            chord,
                            action,
                            native_id,
                            route: Some(Arc::new(())),
                        },
                    );
                }
                Err(reason) => failures.push(ShortcutFailure { id, reason }),
            }
        }
        failures
    }

    #[cfg(all(feature = "native-controls", windows))]
    pub(super) fn registered_id(&self, id: u32) -> Option<u32> {
        self.bindings
            .get(&id)
            .filter(|binding| binding.route.is_some())
            .map(|binding| binding.native_id)
    }

    #[cfg(any(test, all(feature = "native-controls", windows)))]
    pub(super) fn retain_registered(&mut self, selected: Option<u32>) -> Vec<ShortcutFailure> {
        self.remove_unwanted(|id, _| Some(id) == selected)
    }

    pub(super) fn clear(&mut self) -> Vec<ShortcutFailure> {
        self.remove_unwanted(|_, _| false)
    }

    fn remove_unwanted(
        &mut self,
        keep: impl Fn(u32, &Registered<R::Chord>) -> bool,
    ) -> Vec<ShortcutFailure> {
        let mut failures = Vec::new();
        self.bindings.retain(|&id, binding| {
            if binding.route.is_some() && keep(id, binding) {
                return true;
            }
            binding.route = None;
            match self.registrar.unregister(binding.native_id, &binding.chord) {
                Ok(()) => false,
                Err(reason) => {
                    failures.push(ShortcutFailure {
                        id,
                        reason: ShortcutFailureReason::UnregisterFailed(reason),
                    });
                    true
                }
            }
        });
        failures
    }

    pub(super) fn capture(&self, id: u32, context: &NativeContext) -> Option<NativeInvocation> {
        if context.safe_mode {
            return None;
        }
        let binding = self
            .bindings
            .values()
            .find(|binding| binding.native_id == id)?;
        let command = match binding.action {
            ShortcutAction::ShowWindow => NativeCommand::ShowWindow,
            ShortcutAction::ToggleLightweight => NativeCommand::ToggleLightweight,
            ShortcutAction::ToggleConnection => NativeCommand::Host(context.connection_intent()),
            ShortcutAction::SetMode(mode) => {
                NativeCommand::Runtime(RuntimeAction::SetMode { mode })
            }
            ShortcutAction::CycleMode => {
                let mode = match context.mode {
                    Mode::Rule => Mode::Global,
                    Mode::Global => Mode::Direct,
                    Mode::Direct => Mode::Rule,
                };
                NativeCommand::Runtime(RuntimeAction::SetMode { mode })
            }
            ShortcutAction::Exit => NativeCommand::Host(HostIntent::Exit),
        };
        Some(NativeInvocation::new(
            context,
            command,
            binding.route.as_ref()?,
            InvocationSource::Shortcut,
        ))
    }
}
