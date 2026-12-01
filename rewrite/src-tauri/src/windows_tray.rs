use std::{cell::RefCell, error::Error, io, sync::atomic::Ordering};

use flclash_contracts::runtime::{AppEvent, IntentDisposition, RUNTIME_EVENT, RuntimeDelta};
use flclash_desktop_host::{
    AttachRequest, AttachedSession, BackgroundHost, DetachDisposition, HostIntent,
    native_controls::{
        Icon, NativeCommand, NativeInvocation, NativeTray, NativeTrayOptions, TrayLabels,
    },
};
use flclash_tauri::{ViewerReadiness, with_editor_pages};
use tauri::{
    AppHandle, Emitter, EventTarget, Manager, RunEvent, WebviewWindow, WebviewWindowBuilder,
    WindowEvent,
    menu::{Menu, MenuItem},
    tray::{MouseButton, MouseButtonState, TrayIconEvent},
};
use uuid::Uuid;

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
        .visible(false)
        .initialization_script(format!(
            "Object.defineProperty(window,'__FLCLASH_VIEWER__',{{value:{credential}}});"
        ));
    with_editor_pages(
        builder,
        app.state::<ViewerReadiness>().inner().clone(),
        Some(session.credential),
    )
    .build()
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
    let session = attach(&background)?;
    let readiness = ViewerReadiness::default();
    readiness.opening(session.credential);
    app.manage(readiness.clone());
    let window = create_window(app, &session).inspect_err(|_| {
        readiness.clear();
        background.detach(session.window, true);
    })?;
    let tray = create_tray(app, background.clone())
        .map_err(|error| eprintln!("Tray unavailable: {error}"))
        .ok();
    let credential = session.credential;
    let token = session.window;
    let mut shell = Shell {
        background,
        readiness: readiness.clone(),
        tray,
        viewer: Viewer::Open(session),
        fallback_exit: None,
        activation: None,
    };
    let prepare = if shell.tray.is_none() {
        shell.install_exit_menu(&window)
    } else {
        Ok(())
    };
    if let Err(error) = prepare.and_then(|_| window.show()) {
        readiness.clear();
        shell.background.detach(token, true);
        return Err(error.into());
    }
    SHELL.with_borrow_mut(|current| *current = Some(shell));
    readiness.opened(credential);
    Ok(())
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
                        eprintln!("Tray command failed: {:?}", error.code);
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
                if !shell.close(app) {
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
