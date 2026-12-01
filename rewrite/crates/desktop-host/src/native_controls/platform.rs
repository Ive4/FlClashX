use super::{
    ConfirmedTrayRuntime, InvocationSource, NativeCommand, NativeContext, NativeInvocation,
    NativeShortcutEvent, NativeShortcutSource, ShortcutBinding, ShortcutFailure,
    ShortcutFailureReason,
    hotkeys::{ShortcutRegistrar, Shortcuts},
    tray_menu::{TrayMenu, TrayView},
};
use crate::{BackgroundHost, DetachReceipt, HostIntent, WindowToken};
use flclash_contracts::{model::Mode, wire::RuntimeAction};
use global_hotkey::{
    GlobalHotKeyManager,
    hotkey::{Code, HotKey},
};
use std::{
    collections::HashMap,
    fmt,
    marker::PhantomData,
    rc::Rc,
    sync::{
        Arc,
        atomic::{AtomicU32, Ordering},
    },
};
use tray_icon::{
    Icon, TrayIcon,
    menu::{self, CheckMenuItem, Menu, MenuItem, PredefinedMenuItem, Submenu},
};

#[derive(Default)]
pub struct TrayLabels {
    pub show: String,
    pub lightweight: String,
    pub start: String,
    pub stop: String,
    pub rule: String,
    pub global: String,
    pub direct: String,
    pub nodes: String,
    pub exit: String,
}

pub struct NativeTrayOptions {
    pub icon: Icon,
    pub tooltip: String,
    pub template: bool,
    pub labels: TrayLabels,
}

#[derive(Debug)]
pub enum TraySetupError {
    Icon(tray_icon::Error),
    Menu(menu::Error),
}

impl fmt::Display for TraySetupError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Icon(error) => write!(formatter, "tray icon: {error}"),
            Self::Menu(error) => write!(formatter, "tray menu: {error}"),
        }
    }
}

impl std::error::Error for TraySetupError {}

pub struct NativeTray {
    background: BackgroundHost,
    icon: TrayIcon,
    icon_route: Arc<()>,
    menu: RenderedMenu,
    view: TrayView,
    labels: TrayLabels,
    tooltip: String,
    host_only: bool,
}

impl NativeTray {
    /// Build on the caller's running Windows event loop or macOS main thread.
    pub fn new(
        background: BackgroundHost,
        options: NativeTrayOptions,
        runtime: Option<ConfirmedTrayRuntime<'_>>,
    ) -> Result<Self, TraySetupError> {
        Self::create(background, options, runtime, false)
    }

    pub fn host_controls(
        background: BackgroundHost,
        options: NativeTrayOptions,
    ) -> Result<Self, TraySetupError> {
        Self::create(background, options, None, true)
    }

    fn create(
        background: BackgroundHost,
        options: NativeTrayOptions,
        runtime: Option<ConfirmedTrayRuntime<'_>>,
        host_only: bool,
    ) -> Result<Self, TraySetupError> {
        #[cfg(target_os = "macos")]
        if objc2::MainThreadMarker::new().is_none() {
            return Err(TraySetupError::Icon(tray_icon::Error::NotMainThread));
        }

        let context = background.desktop_host().native_context();
        let view = TrayView::new(&context, runtime);
        let (native, menu) = build_menu(&view, &options.labels, &context, host_only)
            .map_err(TraySetupError::Menu)?;
        let builder = TrayIcon::builder();
        #[cfg(target_os = "macos")]
        let builder = if options.template {
            builder.with_icon_templated(options.icon)
        } else {
            builder.with_icon(options.icon)
        };
        #[cfg(windows)]
        let builder = builder.with_icon(options.icon);
        let icon = builder
            .with_tooltip(&options.tooltip)
            .with_menu_on_left_click(false)
            .with_menu(Box::new(native))
            .build()
            .map_err(TraySetupError::Icon)?;
        confirm_icon(&icon, &options.tooltip).map_err(TraySetupError::Icon)?;

        Ok(Self {
            background,
            icon,
            icon_route: Arc::new(()),
            menu,
            view,
            labels: options.labels,
            tooltip: options.tooltip,
            host_only,
        })
    }

    pub fn refresh(
        &mut self,
        runtime: Option<ConfirmedTrayRuntime<'_>>,
    ) -> Result<(), TraySetupError> {
        let context = self.background.desktop_host().native_context();
        let view = TrayView::new(&context, runtime);
        if self.menu.routes.matches_context(&context) && self.view == view {
            return Ok(());
        }

        let (native, menu) = build_menu(&view, &self.labels, &context, self.host_only)
            .map_err(TraySetupError::Menu)?;
        self.icon.set_menu(Some(Box::new(native)));
        self.menu = menu;
        self.view = view;
        Ok(())
    }

    pub fn detach(&self, window: WindowToken) -> DetachReceipt {
        let tray_ready = confirm_icon(&self.icon, &self.tooltip).is_ok();
        self.background.detach(window, tray_ready)
    }

    /// Resolve the native event before handing an invocation to asynchronous code.
    pub fn menu_event(&self, id: &str) -> Option<NativeInvocation> {
        if let Some((item, confirmed)) = self.menu.checks.get(id) {
            // Muda toggles before sending the event. Keep checks based on confirmed state.
            item.set_checked(*confirmed);
        }
        let context = self.background.desktop_host().native_context();
        self.menu.routes.capture(id, &context)
    }

    /// Forward the ID from a left click release on the caller's tray event loop.
    pub fn icon_click(&self, id: &str) -> Option<NativeInvocation> {
        if id != self.icon.id().as_ref() {
            return None;
        }
        let context = self.background.desktop_host().native_context();
        Some(NativeInvocation::new(
            &context,
            NativeCommand::ShowWindow,
            &self.icon_route,
            InvocationSource::Tray,
        ))
    }
}

fn confirm_icon(icon: &TrayIcon, tooltip: &str) -> tray_icon::Result<()> {
    // Windows build can succeed before Explorer accepts the icon. The shell acknowledges this update.
    icon.set_tooltip(Some(tooltip))
}

struct RenderedMenu {
    routes: TrayMenu,
    checks: HashMap<String, (CheckMenuItem, bool)>,
}

impl RenderedMenu {
    fn checkbox(&mut self, command: NativeCommand, label: &str, checked: bool) -> CheckMenuItem {
        let id = self.routes.bind(command);
        let item = CheckMenuItem::with_id(&id, label, true, checked, None);
        self.checks.insert(id, (item.clone(), checked));
        item
    }
}

fn build_menu(
    view: &TrayView,
    labels: &TrayLabels,
    context: &NativeContext,
    host_only: bool,
) -> menu::Result<(Menu, RenderedMenu)> {
    let menu = Menu::new();
    let mut rendered = RenderedMenu {
        routes: TrayMenu::new(context),
        checks: HashMap::new(),
    };
    let show = rendered.routes.bind(NativeCommand::ShowWindow);
    let running = rendered.routes.bind(NativeCommand::Host(view.connection));
    let connection_label = if view.connection == HostIntent::Stop {
        &labels.stop
    } else {
        &labels.start
    };
    if host_only {
        menu.append(&MenuItem::with_id(show, &labels.show, true, None))?;
        if !view.safe_mode {
            menu.append(&MenuItem::with_id(running, connection_label, true, None))?;
        }
        let exit = rendered.routes.bind(NativeCommand::Host(HostIntent::Exit));
        menu.append_items(&[
            &PredefinedMenuItem::separator(),
            &MenuItem::with_id(exit, &labels.exit, true, None),
        ])?;
        return Ok((menu, rendered));
    }
    menu.append_items(&[
        &MenuItem::with_id(show, &labels.show, true, None),
        &rendered.checkbox(
            NativeCommand::ToggleLightweight,
            &labels.lightweight,
            !view.attached,
        ),
        &MenuItem::with_id(running, connection_label, true, None),
        &PredefinedMenuItem::separator(),
    ])?;

    for (mode, label) in [
        (Mode::Rule, &labels.rule),
        (Mode::Global, &labels.global),
        (Mode::Direct, &labels.direct),
    ] {
        let command = NativeCommand::Runtime(RuntimeAction::SetMode { mode });
        menu.append(&rendered.checkbox(command, label, view.mode == mode))?;
    }

    let groups = Submenu::new(&labels.nodes, !view.groups.is_empty());
    let mut counts = HashMap::new();
    for group in &view.groups {
        *counts.entry(group.group.name.as_str()).or_insert(0) += 1;
    }
    for group in &view.groups {
        let name = &group.group.name;
        let label = if counts[name.as_str()] > 1 {
            format!("{name} ({})", group.group.source_id.0)
        } else {
            name.clone()
        };
        let nodes = Submenu::new(label, !group.nodes.is_empty());
        for node in &group.nodes {
            let command = NativeCommand::Runtime(RuntimeAction::SelectNode { node: node.clone() });
            let checked = group.selected.as_ref() == Some(node);
            nodes.append(&rendered.checkbox(command, &node.name, checked))?;
        }
        groups.append(&nodes)?;
    }

    let exit = rendered.routes.bind(NativeCommand::Host(HostIntent::Exit));
    menu.append_items(&[
        &groups,
        &PredefinedMenuItem::separator(),
        &MenuItem::with_id(exit, &labels.exit, true, None),
    ])?;
    Ok((menu, rendered))
}

pub struct NativeShortcuts {
    background: Arc<BackgroundHost>,
    registry: Shortcuts<PlatformRegistrar>,
    event_loop_thread: PhantomData<Rc<()>>,
}

impl NativeShortcuts {
    /// Own this registry on the same event loop that supplies keyboard events.
    pub fn new(background: BackgroundHost) -> Self {
        Self {
            background: Arc::new(background),
            registry: Shortcuts::new(PlatformRegistrar::default()),
            event_loop_thread: PhantomData,
        }
    }

    pub fn event_source(&self) -> NativeShortcutSource {
        NativeShortcutSource(Arc::downgrade(&self.background))
    }

    /// Reapply after preference or diagnostic-mode changes.
    pub fn configure(&mut self, bindings: &[ShortcutBinding]) -> Vec<ShortcutFailure> {
        let context = self.background.desktop_host().native_context();
        let failures = self.registry.configure(&context, bindings);
        if context.safe_mode {
            self.registry = Shortcuts::new(PlatformRegistrar::default());
        }
        failures
    }

    #[cfg(windows)]
    pub fn canonical_accelerator(text: &str) -> Result<String, ShortcutFailureReason> {
        Ok(PlatformRegistrar::parse(text)?.into_string())
    }

    #[cfg(windows)]
    pub fn registered_id(&self, id: u32) -> Option<u32> {
        self.registry.registered_id(id)
    }

    #[cfg(windows)]
    pub fn retain_registered(&mut self, selected: Option<u32>) -> Vec<ShortcutFailure> {
        self.registry.retain_registered(selected)
    }

    #[cfg(windows)]
    pub fn reset(&mut self) {
        self.registry = Shortcuts::new(PlatformRegistrar::default());
    }

    pub fn shortcut_event(&self, event: NativeShortcutEvent) -> Option<NativeInvocation> {
        event.resolve(&self.registry)
    }

    pub fn close(mut self) -> Vec<ShortcutFailure> {
        self.release()
    }

    fn release(&mut self) -> Vec<ShortcutFailure> {
        let failures = self.registry.clear();
        self.registry = Shortcuts::new(PlatformRegistrar::default());
        failures
    }
}

impl Drop for NativeShortcuts {
    fn drop(&mut self) {
        self.registry.clear();
    }
}

#[derive(Default)]
struct PlatformRegistrar {
    manager: Option<GlobalHotKeyManager>,
}

impl ShortcutRegistrar for PlatformRegistrar {
    type Chord = HotKey;

    fn parse(text: &str) -> Result<HotKey, ShortcutFailureReason> {
        parse_accelerator(text, cfg!(target_os = "macos"))
    }

    fn register(&mut self, chord: &HotKey) -> Result<u32, ShortcutFailureReason> {
        #[cfg(target_os = "macos")]
        if objc2::MainThreadMarker::new().is_none() {
            return Err(ShortcutFailureReason::RegisterFailed(
                "global shortcuts require the macOS main thread".into(),
            ));
        }

        if self.manager.is_none() {
            let manager = GlobalHotKeyManager::new()
                .map_err(|error| ShortcutFailureReason::RegisterFailed(error.to_string()))?;
            self.manager = Some(manager);
        }
        let manager = self.manager.as_ref().unwrap();

        // The OS can deliver a queued press after unregister. Never reuse a registered ID.
        static NEXT_ID: AtomicU32 = AtomicU32::new(1);
        let id = NEXT_ID
            .try_update(Ordering::Relaxed, Ordering::Relaxed, |id| {
                (id <= 0xbfff).then(|| id + 1)
            })
            .map_err(|_| {
                ShortcutFailureReason::RegisterFailed("native shortcut IDs exhausted".into())
            })?;
        manager
            .register(HotKey { id, ..*chord })
            .map_err(|error| match error {
                global_hotkey::Error::AlreadyRegistered(_) => ShortcutFailureReason::Conflict,
                #[cfg(windows)]
                global_hotkey::Error::FailedToRegister(reason) => {
                    ShortcutFailureReason::InvalidAccelerator(reason)
                }
                error => ShortcutFailureReason::RegisterFailed(error.to_string()),
            })?;
        Ok(id)
    }

    fn unregister(&mut self, id: u32, chord: &HotKey) -> Result<(), String> {
        self.manager
            .as_ref()
            .expect("owned shortcuts require a native manager")
            .unregister(HotKey { id, ..*chord })
            .map_err(|error| error.to_string())
    }
}

fn parse_accelerator(text: &str, macos: bool) -> Result<HotKey, ShortcutFailureReason> {
    let chord = text
        .parse::<HotKey>()
        .map_err(|error| ShortcutFailureReason::InvalidAccelerator(error.to_string()))?;
    if chord.mods.is_empty() {
        return Err(ShortcutFailureReason::InvalidAccelerator(
            "a global shortcut needs a modifier".into(),
        ));
    }
    // The macOS media event tap resolves chord-derived IDs and can retain a failed registration.
    if macos
        && matches!(
            chord.key,
            Code::MediaFastForward
                | Code::MediaPlayPause
                | Code::MediaRewind
                | Code::MediaTrackNext
                | Code::MediaTrackPrevious
        )
    {
        return Err(ShortcutFailureReason::InvalidAccelerator(
            "this accelerator requires an unsupported macOS media event tap".into(),
        ));
    }
    Ok(chord)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn macos_rejects_media_tap_chords_and_accepts_volume_chords() {
        for media in ["Shift+MediaPlayPause", "Ctrl+MediaTrackNext"] {
            assert!(matches!(
                parse_accelerator(media, true),
                Err(ShortcutFailureReason::InvalidAccelerator(_))
            ));
            assert!(parse_accelerator(media, false).is_ok());
        }
        assert_eq!(
            parse_accelerator("Ctrl+VolumeUp", true).unwrap().key,
            Code::AudioVolumeUp
        );
        assert!(parse_accelerator("Ctrl+A", true).is_ok());
    }
}
