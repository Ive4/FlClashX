use std::{
    cell::RefCell,
    error::Error,
    io,
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicU32, Ordering},
        mpsc,
    },
    time::Duration,
};

use flclash_contracts::{
    config::ConnectionShortcutStatus,
    model::{AppError, ErrorCode},
};

use flclash_contracts::runtime::{AppEvent, IntentDisposition, RUNTIME_EVENT, RuntimeDelta};
use flclash_desktop_host::{
    AttachRequest, AttachedSession, AttachmentCredential, BackgroundHost, DetachDisposition,
    HostIntent,
    native_controls::{
        GlobalHotKeyEvent, Icon, NativeCommand, NativeInvocation, NativeShortcuts, NativeTray,
        NativeTrayOptions, ShortcutAction, ShortcutBinding, ShortcutFailureReason, TrayLabels,
    },
};
use flclash_tauri::{
    CompleteConnectionShortcut, ConnectionShortcut, ViewerReadiness, with_editor_pages,
};
use tauri::{
    AppHandle, Emitter, EventTarget, Manager, RunEvent, WebviewWindow, WebviewWindowBuilder,
    WindowEvent,
    menu::{Menu, MenuItem},
    tray::{MouseButton, MouseButtonState, TrayIconEvent},
};
use uuid::Uuid;
use windows_sys::Win32::Graphics::Dwm::{
    DWMWA_WINDOW_CORNER_PREFERENCE, DWMWCP_ROUND, DwmSetWindowAttribute,
};

use super::{RuntimeHost, exit_after, request_exit};

thread_local! {
    static SHELL: RefCell<Option<Shell>> = const { RefCell::new(None) };
}

enum Viewer {
    Open(AttachedSession),
    Closing { show_requested: bool },
    Detached,
    Opening(AttachedSession),
}

struct Shell {
    background: BackgroundHost,
    readiness: ViewerReadiness,
    tray: Option<NativeTray>,
    shortcuts: WindowsShortcuts,
    viewer: Viewer,
    fallback_exit: Option<String>,
    activation: Option<tokio::sync::oneshot::Sender<bool>>,
}

fn attach(background: &BackgroundHost) -> Result<AttachedSession, io::Error> {
    background
        .attach(AttachRequest {
            expected: background.status().window,
            client_id: Uuid::new_v4(),
        })
        .map_err(|_| io::Error::other("Cannot attach the main window"))
}

fn create_window(app: &AppHandle, session: &AttachedSession) -> tauri::Result<WebviewWindow> {
    let credential = serde_json::to_string(&session.credential)?;
    let builder = WebviewWindowBuilder::from_config(app, &app.config().app.windows[0])?
        .decorations(false)
        .shadow(true)
        .visible(false)
        .initialization_script(format!(
            "Object.defineProperty(window,'__FLCLASH_VIEWER__',{{value:{credential}}});"
        ));
    let window = with_editor_pages(
        builder,
        app.state::<ViewerReadiness>().inner().clone(),
        Some(session.credential),
    )
    .build()?;
    if let Ok(hwnd) = window.hwnd() {
        let preference = DWMWCP_ROUND;
        unsafe {
            DwmSetWindowAttribute(
                hwnd.0,
                DWMWA_WINDOW_CORNER_PREFERENCE as u32,
                (&raw const preference).cast(),
                std::mem::size_of_val(&preference) as u32,
            )
        };
    }
    Ok(window)
}

fn create_tray(app: &AppHandle, background: BackgroundHost) -> Result<NativeTray, Box<dyn Error>> {
    let image = app
        .default_window_icon()
        .ok_or_else(|| io::Error::other("Missing application icon"))?;
    let icon = Icon::from_rgba(image.rgba().to_vec(), image.width(), image.height())?;
    Ok(NativeTray::host_controls(
        background,
        NativeTrayOptions {
            icon,
            tooltip: "FlClashX".into(),
            template: false,
            labels: TrayLabels {
                show: "显示窗口".into(),
                start: "启动连接".into(),
                stop: "停止连接".into(),
                exit: "退出应用".into(),
                ..Default::default()
            },
        },
    )?)
}

pub(super) fn setup(app: &AppHandle) -> Result<(), Box<dyn Error>> {
    let background = app.state::<BackgroundHost>().inner().clone();
    let host = app.state::<RuntimeHost>();
    let controller = Arc::new(ShortcutController(app.clone()));
    let mut shortcuts = WindowsShortcuts::new(background.clone(), controller.clone());
    if host.service.is_safe_mode() {
        shortcuts.clear();
    } else if let Err(error) = host.service.saved_connection_shortcut().and_then(|saved| {
        let prepared = shortcuts.stage(saved.as_deref())?;
        shortcuts.finish(prepared, true);
        Ok(())
    }) {
        shortcuts.issue = Some(error);
    }
    let readiness = ViewerReadiness::default();
    app.manage(readiness.clone());
    let tray = create_tray(app, background.clone())
        .map_err(|error| eprintln!("Tray unavailable: {error}"))
        .ok();
    let mut shell = Shell {
        background,
        readiness: readiness.clone(),
        tray,
        shortcuts,
        viewer: Viewer::Detached,
        fallback_exit: None,
        activation: None,
    };
    let credential = if !host.service.starts_hidden() || shell.tray.is_none() {
        let session = attach(&shell.background)?;
        readiness.opening(session.credential);
        let window = create_window(app, &session).inspect_err(|_| {
            readiness.clear();
            shell.background.detach(session.window, true);
        })?;
        let prepare = if shell.tray.is_none() {
            shell.install_exit_menu(&window)
        } else {
            Ok(())
        };
        if let Err(error) = prepare.and_then(|_| window.show()) {
            readiness.clear();
            shell.background.detach(session.window, true);
            return Err(error.into());
        }
        let credential = session.credential;
        shell.viewer = Viewer::Open(session);
        Some(credential)
    } else {
        None
    };
    shell.refresh();
    SHELL.with_borrow_mut(|current| *current = Some(shell));
    let controller: Arc<dyn ConnectionShortcut> = controller;
    host.service
        .install_connection_shortcut(Arc::downgrade(&controller));
    if let Some(credential) = credential {
        readiness.opened(credential);
    }
    Ok(())
}

struct ShortcutController(AppHandle);

impl ShortcutController {
    fn on_main<T: Send + 'static>(
        &self,
        operation: impl FnOnce(&mut WindowsShortcuts, &AppHandle) -> Result<T, AppError>
        + Send
        + 'static,
    ) -> Result<T, AppError> {
        let (reply, result) = mpsc::sync_channel(1);
        let pending = Arc::new(AtomicBool::new(true));
        let queued = pending.clone();
        let app = self.0.clone();
        self.0
            .run_on_main_thread(move || {
                if queued.swap(false, Ordering::AcqRel) {
                    SHELL.with_borrow_mut(|shell| {
                        if let Some(shell) = shell {
                            let outcome = operation(&mut shell.shortcuts, &app);
                            let _ = reply.send(outcome);
                        }
                    });
                }
            })
            .map_err(|_| shortcut_error(ErrorCode::NetworkUnavailable))?;
        match result.recv_timeout(Duration::from_secs(2)) {
            Ok(value) => value,
            Err(mpsc::RecvTimeoutError::Timeout) if !pending.swap(false, Ordering::AcqRel) => {
                result
                    .recv()
                    .map_err(|_| shortcut_error(ErrorCode::NetworkUnavailable))?
            }
            Err(_) => Err(shortcut_error(ErrorCode::NetworkUnavailable)),
        }
    }
}

impl ConnectionShortcut for ShortcutController {
    fn prepare(
        &self,
        viewer: Option<AttachmentCredential>,
        accelerator: Option<&str>,
    ) -> Result<CompleteConnectionShortcut, AppError> {
        let accelerator = accelerator.map(str::to_owned);
        let prepared = self.on_main(move |shortcuts, app| {
            let background = app.state::<BackgroundHost>();
            if exiting(app)
                || viewer.is_some_and(|credential| !background.authorizes_viewer(credential))
            {
                return Err(AppError::new(ErrorCode::StaleSession));
            }
            if app.state::<RuntimeHost>().service.is_safe_mode() {
                return Err(shortcut_error(ErrorCode::UnsupportedConfig));
            }
            shortcuts.stage(accelerator.as_deref())
        })?;
        let app = self.0.clone();
        // Post before releasing the settings permit so subsequent reads follow this decision.
        Ok(Box::new(move |saved| {
            let handle = app.clone();
            let _ = app.run_on_main_thread(move || {
                SHELL.with_borrow_mut(|shell| {
                    if let Some(shell) = shell {
                        if handle.state::<RuntimeHost>().service.is_safe_mode() {
                            shell.shortcuts.clear();
                        } else {
                            shell.shortcuts.finish(prepared, saved);
                        }
                    }
                });
            });
        }))
    }

    fn status(&self) -> ConnectionShortcutStatus {
        self.on_main(|shortcuts, _| Ok(shortcuts.status()))
            .unwrap_or_else(|error| ConnectionShortcutStatus::Unavailable { error })
    }
}

struct RegisteredShortcut {
    binding: ShortcutBinding,
    native_id: u32,
}

struct WindowsShortcuts {
    native: NativeShortcuts,
    active_id: Arc<AtomicU32>,
    active: Option<RegisteredShortcut>,
    next_id: u32,
    issue: Option<AppError>,
    _controller: Arc<ShortcutController>,
}

impl WindowsShortcuts {
    fn new(background: BackgroundHost, controller: Arc<ShortcutController>) -> Self {
        let native = NativeShortcuts::new(background);
        let source = native.event_source();
        let active_id = Arc::new(AtomicU32::new(0));
        let registered = active_id.clone();
        let dispatcher = Arc::downgrade(&controller);
        GlobalHotKeyEvent::set_event_handler(Some(move |event: GlobalHotKeyEvent| {
            let id = event.id();
            if id != registered.load(Ordering::Acquire) {
                return;
            }
            if let Some(event) = source.capture(event, None)
                && let Some(dispatcher) = dispatcher.upgrade()
            {
                let app = dispatcher.0.clone();
                let _ = dispatcher.0.run_on_main_thread(move || {
                    SHELL.with_borrow_mut(|shell| {
                        if let Some(shell) = shell
                            && id == shell.shortcuts.active_id.load(Ordering::Acquire)
                            && let Some(action) = shell.shortcuts.native.shortcut_event(event)
                        {
                            shell.invoke(&app, action);
                        }
                    });
                });
            }
        }));
        Self {
            native,
            active_id,
            active: None,
            next_id: 1,
            issue: None,
            _controller: controller,
        }
    }

    fn stage(&mut self, accelerator: Option<&str>) -> Result<Option<RegisteredShortcut>, AppError> {
        let Some(accelerator) = accelerator else {
            return Ok(None);
        };
        let accelerator =
            NativeShortcuts::canonical_accelerator(accelerator).map_err(shortcut_failure)?;
        let active = self.active.as_ref();
        if let Some(active) = active
            && active.binding.accelerator == accelerator
        {
            return Ok(Some(RegisteredShortcut {
                binding: active.binding.clone(),
                native_id: active.native_id,
            }));
        }

        let id = self.next_id;
        self.next_id += 1;
        let binding = ShortcutBinding {
            id,
            accelerator,
            action: ShortcutAction::ToggleConnection,
        };
        let mut bindings: Vec<_> = active.iter().map(|active| active.binding.clone()).collect();
        bindings.push(binding.clone());
        let failures = self.native.configure(&bindings);
        let native_id = self.native.registered_id(id).ok_or_else(|| {
            failures
                .into_iter()
                .find(|failure| failure.id == id)
                .map_or_else(
                    || shortcut_error(ErrorCode::NetworkUnavailable),
                    |failure| shortcut_failure(failure.reason),
                )
        })?;
        Ok(Some(RegisteredShortcut { binding, native_id }))
    }

    fn finish(&mut self, prepared: Option<RegisteredShortcut>, saved: bool) {
        if saved {
            self.active = prepared;
            self.issue = None;
        }
        let active = self.active.as_ref();
        let failures = self
            .native
            .retain_registered(active.map(|active| active.binding.id));
        if !failures.is_empty() {
            eprintln!("Cannot release a previous connection shortcut; will retry");
        }
        let id = active.map_or(0, |active| active.native_id);
        self.active_id.store(id, Ordering::Release);
    }

    fn status(&self) -> ConnectionShortcutStatus {
        match &self.issue {
            Some(error) => ConnectionShortcutStatus::Unavailable {
                error: error.clone(),
            },
            None if self.active.is_some() => ConnectionShortcutStatus::Registered {},
            None => ConnectionShortcutStatus::Disabled {},
        }
    }

    fn clear(&mut self) {
        self.active_id.store(0, Ordering::Release);
        self.issue = Some(shortcut_error(ErrorCode::UnsupportedConfig));
        self.active = None;
        self.native.reset();
    }
}

fn shortcut_error(code: ErrorCode) -> AppError {
    AppError {
        retryable: code == ErrorCode::NetworkUnavailable,
        field: Some("toggleConnectionShortcut".into()),
        ..AppError::new(code)
    }
}

fn shortcut_failure(reason: ShortcutFailureReason) -> AppError {
    shortcut_error(match reason {
        ShortcutFailureReason::InvalidAccelerator(_) => ErrorCode::ValidationFailed,
        ShortcutFailureReason::Conflict => ErrorCode::PermissionDenied,
        _ => ErrorCode::NetworkUnavailable,
    })
}

impl Shell {
    fn install_exit_menu(&mut self, window: &WebviewWindow) -> tauri::Result<()> {
        if self.fallback_exit.is_none() {
            let id = format!("window-exit-{}", Uuid::new_v4());
            let exit = MenuItem::with_id(window, &id, "退出应用", true, None::<&str>)?;
            window.set_menu(Menu::with_items(window, &[&exit])?)?;
            self.fallback_exit = Some(id);
        }
        Ok(())
    }

    fn invoke(&mut self, app: &AppHandle, action: NativeInvocation) {
        if !action.is_current(&self.background) || exiting(app) {
            return;
        }
        let background = self.background.clone();
        match action.command() {
            NativeCommand::ShowWindow => {
                self.show(app);
            }
            NativeCommand::Host(HostIntent::Exit) => exit_after(app, 0, async move {
                background
                    .native_action(&action)
                    .await
                    .map(|receipt| receipt.disposition != IntentDisposition::Superseded)
            }),
            NativeCommand::Host(_) => {
                tauri::async_runtime::spawn(async move {
                    if let Err(error) = background.native_action(&action).await {
                        eprintln!("Desktop command failed: {:?}", error.code);
                    }
                });
            }
            _ => {}
        }
    }

    fn show(&mut self, app: &AppHandle) -> bool {
        match &mut self.viewer {
            Viewer::Open(session) => {
                if self.background.authorizes_viewer(session.credential)
                    && let Some(window) = app.get_webview_window("main")
                {
                    if window.unminimize().and_then(|_| window.show()).is_err() {
                        return false;
                    }
                    return focus_visible(&window);
                }
                return false;
            }
            Viewer::Closing { show_requested } => *show_requested = true,
            Viewer::Opening(_) => {}
            Viewer::Detached => {
                let Ok(session) = attach(&self.background) else {
                    return false;
                };
                self.readiness.opening(session.credential);
                self.viewer = Viewer::Opening(session.clone());
                self.refresh();
                let app = app.clone();
                tauri::async_runtime::spawn_blocking(move || {
                    let result = create_window(&app, &session);
                    let handle = app.clone();
                    let _ = app.run_on_main_thread(move || {
                        SHELL.with_borrow_mut(|shell| {
                            if let Some(shell) = shell {
                                shell.finish_open(&handle, session, result);
                            }
                        });
                    });
                });
            }
        }
        true
    }

    fn finish_open(
        &mut self,
        app: &AppHandle,
        session: AttachedSession,
        window: tauri::Result<WebviewWindow>,
    ) {
        let current =
            matches!(&self.viewer, Viewer::Opening(pending) if pending.window == session.window);
        if !current {
            if let Ok(window) = window {
                let _ = window.destroy();
            }
            return;
        }
        match window {
            Ok(window) => {
                if exiting(app)
                    || !self.background.authorizes_viewer(session.credential)
                    || window.show().is_err()
                {
                    self.readiness.clear();
                    self.complete_activation(false);
                    self.background.detach(session.window, true);
                    self.viewer = Viewer::Closing {
                        show_requested: false,
                    };
                    self.refresh();
                    if window.destroy().is_err() {
                        request_exit(app, 0);
                    }
                    return;
                }
                let credential = session.credential;
                self.viewer = Viewer::Open(session);
                self.readiness.opened(credential);
                self.complete_activation(focus_visible(&window));
            }
            Err(error) => {
                eprintln!("Cannot reopen main window: {error}");
                self.readiness.clear();
                self.complete_activation(false);
                self.background.detach(session.window, true);
                self.viewer = Viewer::Detached;
                self.refresh();
            }
        }
    }

    fn close(&mut self, app: &AppHandle) -> bool {
        let Viewer::Open(session) = &self.viewer else {
            return false;
        };
        if exiting(app) {
            return false;
        }
        let disposition = self
            .tray
            .as_ref()
            .map(|tray| tray.detach(session.window).disposition);
        if disposition == Some(DetachDisposition::Detached) {
            self.readiness.clear();
            self.viewer = Viewer::Closing {
                show_requested: false,
            };
            self.fallback_exit = None;
            self.refresh();
            true
        } else {
            if let Some(window) = app.get_webview_window("main")
                && self.install_exit_menu(&window).is_err()
            {
                request_exit(app, 0);
            }
            false
        }
    }

    fn destroyed(&mut self, app: &AppHandle) {
        self.readiness.clear();
        let old = std::mem::replace(&mut self.viewer, Viewer::Detached);
        self.fallback_exit = None;
        let reopen = matches!(
            old,
            Viewer::Closing {
                show_requested: true
            }
        );
        if !reopen || exiting(app) {
            self.complete_activation(false);
        }
        if let Viewer::Open(session) | Viewer::Opening(session) = old {
            self.background.detach(session.window, true);
        }
        self.refresh();
        if !exiting(app) {
            if self.tray.is_none() {
                request_exit(app, 0);
            } else if reopen {
                if !self.show(app) {
                    self.complete_activation(false);
                }
            }
        }
    }

    fn complete_activation(&mut self, shown: bool) {
        if let Some(reply) = self.activation.take() {
            let _ = reply.send(shown);
        }
    }

    fn refresh(&mut self) {
        if let Some(tray) = &mut self.tray
            && let Err(error) = tray.refresh(None)
        {
            eprintln!("Cannot refresh notification menu: {error}");
        }
    }
}

fn focus_visible(window: &WebviewWindow) -> bool {
    let _ = window.set_focus();
    matches!(window.is_visible(), Ok(true)) && matches!(window.is_minimized(), Ok(false))
}

pub(super) fn activate(app: &AppHandle, reply: tokio::sync::oneshot::Sender<bool>) {
    let handle = app.clone();
    let _ = app.run_on_main_thread(move || {
        SHELL.with_borrow_mut(|shell| {
            let Some(shell) = shell else {
                return;
            };
            if reply.is_closed() || exiting(&handle) || !shell.show(&handle) {
                return;
            }
            if matches!(shell.viewer, Viewer::Open(_)) {
                let _ = reply.send(true);
            } else {
                shell.activation = Some(reply);
            }
        });
    });
}

fn exiting(app: &AppHandle) -> bool {
    app.state::<RuntimeHost>().exit.load(Ordering::Acquire) != 0
}

pub(super) async fn publish(
    app: &AppHandle,
    events: tokio::sync::broadcast::Receiver<AppEvent>,
) -> tauri::Result<()> {
    flclash_tauri::consume_runtime_events(events, |event, lagged| async move {
        let handle = app.clone();
        let (done, receipt) = tokio::sync::oneshot::channel();
        app.run_on_main_thread(move || {
            SHELL.with_borrow_mut(|shell| {
                let Some(shell) = shell else {
                    return;
                };
                if lagged || matches!(event.delta, RuntimeDelta::Phase { .. }) {
                    if handle.state::<RuntimeHost>().service.is_safe_mode() {
                        shell.shortcuts.clear();
                    }
                    shell.refresh();
                }
                if let Viewer::Open(session) = &shell.viewer
                    && event.cursor.session_id == session.cursor.session_id
                    && event.cursor.sequence > session.cursor.sequence
                    && shell.background.authorizes_viewer(session.credential)
                    && let Err(error) =
                        handle.emit_to(EventTarget::webview_window("main"), RUNTIME_EVENT, event)
                {
                    eprintln!("Cannot deliver runtime event: {error}");
                }
            });
            let _ = done.send(());
        })?;
        let _ = receipt.await;
        Ok(())
    })
    .await
}

pub(super) fn handle_event(app: &AppHandle, event: &RunEvent) -> bool {
    if matches!(event, RunEvent::Exit) {
        if let Some(readiness) = app.try_state::<ViewerReadiness>() {
            readiness.clear();
        }
        SHELL.with_borrow_mut(Option::take);
        return false;
    }
    SHELL.with_borrow_mut(|shell| {
        let Some(shell) = shell else {
            return false;
        };
        match event {
            RunEvent::WindowEvent {
                label,
                event: WindowEvent::CloseRequested { api, .. },
                ..
            } if label == "main" => {
                if shell.tray.is_none() || !app.state::<RuntimeHost>().service.keeps_running_on_close() {
                    api.prevent_close();
                    request_exit(app, 0);
                } else if !shell.close(app) {
                    api.prevent_close();
                }
            }
            RunEvent::WindowEvent {
                label,
                event: WindowEvent::Destroyed,
                ..
            } if label == "main" => shell.destroyed(app),
            RunEvent::ExitRequested {
                code: None, api, ..
            } if shell.tray.is_some() && !exiting(app) => api.prevent_exit(),
            RunEvent::MenuEvent(event) => {
                let id = event.id().as_ref();
                if shell.fallback_exit.as_deref() == Some(id) {
                    request_exit(app, 0);
                } else if let Some(invocation) =
                    shell.tray.as_ref().and_then(|tray| tray.menu_event(id))
                {
                    shell.invoke(app, invocation);
                }
            }
            RunEvent::TrayIconEvent(TrayIconEvent::Click {
                id,
                button: MouseButton::Left,
                button_state: MouseButtonState::Up,
                ..
            }) => {
                if let Some(invocation) = shell
                    .tray
                    .as_ref()
                    .and_then(|tray| tray.icon_click(id.as_ref()))
                {
                    shell.invoke(app, invocation);
                }
            }
            _ => return false,
        }
        true
    })
}
