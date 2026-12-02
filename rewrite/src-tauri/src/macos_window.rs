use std::{cell::RefCell, io, sync::atomic::Ordering};

use flclash_desktop_host::{AttachRequest, AttachedSession, BackgroundHost};
use flclash_tauri::{ViewerReadiness, with_editor_pages};
use tauri::{
    AppHandle, Manager, RunEvent, WebviewWindowBuilder, WindowEvent,
    menu::{Menu, MenuItem, MenuItemKind},
};
use uuid::Uuid;

use super::{RuntimeHost, request_exit};

const QUIT: &str = "flclash-macos-quit";

#[derive(Default)]
enum Viewer {
    #[default]
    Detached,
    Open(AttachedSession),
    Closing {
        reopen: bool,
    },
}

thread_local! {
    static VIEWER: RefCell<Viewer> = const { RefCell::new(Viewer::Detached) };
}

pub(super) fn setup(app: &AppHandle) -> tauri::Result<()> {
    let menu = Menu::default(app)?;
    let top = menu.items()?;
    let application = top
        .first()
        .and_then(MenuItemKind::as_submenu)
        .ok_or_else(|| io::Error::other("Missing macOS application menu"))?;
    let items = application.items()?;
    let index = items
        .len()
        .checked_sub(1)
        .ok_or_else(|| io::Error::other("Missing macOS Quit menu item"))?;
    // AppKit's built-in Quit skips Tauri's cancellable exit request.
    application.remove_at(index)?;
    application.append(&MenuItem::with_id(
        app,
        QUIT,
        format!("Quit {}", app.package_info().name),
        true,
        Some("Cmd+Q"),
    )?)?;
    app.set_menu(menu)?;
    app.manage(ViewerReadiness::default());
    if app.state::<RuntimeHost>().service.starts_hidden() {
        Ok(())
    } else {
        open(app)
    }
}

fn exiting(app: &AppHandle) -> bool {
    app.try_state::<RuntimeHost>()
        .is_none_or(|host| host.exit.load(Ordering::Acquire) != 0)
}

fn open(app: &AppHandle) -> tauri::Result<()> {
    let background = app.state::<BackgroundHost>();
    let readiness = app.state::<ViewerReadiness>();
    let config = &app.config().app.windows[0];
    let builder = WebviewWindowBuilder::from_config(app, config)?;
    let session = background
        .attach(AttachRequest {
            expected: background.status().window,
            client_id: Uuid::new_v4(),
        })
        .map_err(|_| io::Error::other("Cannot attach the main window"))?;
    readiness.opening(session.credential);
    let result = (|| {
        let credential = serde_json::to_string(&session.credential)?;
        let builder = builder
            .decorations(false)
            .visible(false)
            .initialization_script(format!(
                "Object.defineProperty(window,'__FLCLASH_VIEWER__',{{value:{credential}}});"
            ));
        let window =
            with_editor_pages(builder, readiness.inner().clone(), Some(session.credential))
                .build()?;
        if let Err(error) = window.show() {
            VIEWER.with_borrow_mut(|state| *state = Viewer::Closing { reopen: false });
            let _ = window.destroy();
            return Err(error);
        }
        let _ = window.set_focus();
        Ok(())
    })();
    if let Err(error) = result {
        readiness.clear();
        background.detach(session.window, true);
        return Err(error);
    }
    readiness.opened(session.credential);
    VIEWER.with_borrow_mut(|state| *state = Viewer::Open(session));
    Ok(())
}

fn reopen(app: &AppHandle) {
    if exiting(app) {
        return;
    }
    let detached = VIEWER.with_borrow_mut(|state| match state {
        Viewer::Detached => true,
        Viewer::Open(_) => false,
        Viewer::Closing { reopen } => {
            *reopen = true;
            false
        }
    });
    let result = if detached {
        open(app)
    } else if VIEWER.with_borrow(|state| {
        matches!(state, Viewer::Open(session) if app.state::<BackgroundHost>().authorizes_viewer(session.credential))
    }) && let Some(window) = app.get_webview_window("main")
    {
        #[cfg(target_os = "macos")]
        let _ = app.show();
        window
            .unminimize()
            .and_then(|_| window.show())
            .and_then(|_| window.set_focus())
    } else {
        Ok(())
    };
    if let Err(error) = result {
        eprintln!("Cannot open main window: {error}");
    }
}

fn close(app: &AppHandle) {
    if exiting(app) {
        return;
    }
    let Some(window) = app.get_webview_window("main") else {
        return;
    };
    VIEWER.with_borrow_mut(|state| {
        let Viewer::Open(session) = state else {
            return;
        };
        if let Err(error) = window.destroy() {
            eprintln!("Cannot close main window: {error}");
            return;
        }
        app.state::<ViewerReadiness>().clear();
        // The Dock remains available to open a fresh attachment.
        app.state::<BackgroundHost>().detach(session.window, true);
        *state = Viewer::Closing { reopen: false };
    });
}

fn destroyed(app: &AppHandle) {
    app.state::<ViewerReadiness>().clear();
    match VIEWER.with_borrow_mut(std::mem::take) {
        Viewer::Open(session) => {
            app.state::<BackgroundHost>().detach(session.window, true);
        }
        Viewer::Closing { reopen: true } if !exiting(app) => {
            let app = app.clone();
            tauri::async_runtime::spawn(async move {
                let handle = app.clone();
                let _ = app.run_on_main_thread(move || reopen(&handle));
            });
        }
        _ => {}
    }
}

pub(super) fn handle_event(app: &AppHandle, event: &RunEvent) -> bool {
    match event {
        RunEvent::WindowEvent {
            label,
            event: WindowEvent::CloseRequested { api, .. },
            ..
        } if label == "main" => {
            api.prevent_close();
            if app.state::<RuntimeHost>().service.keeps_running_on_close() {
                close(app);
            } else {
                request_exit(app, 0);
            }
        }
        RunEvent::WindowEvent {
            label,
            event: WindowEvent::Destroyed,
            ..
        } if label == "main" => destroyed(app),
        RunEvent::ExitRequested {
            code: None, api, ..
        } => api.prevent_exit(),
        #[cfg(target_os = "macos")]
        RunEvent::Reopen { .. } => reopen(app),
        RunEvent::MenuEvent(event) if event.id().as_ref() == QUIT => request_exit(app, 0),
        RunEvent::Exit => {
            if let Some(readiness) = app.try_state::<ViewerReadiness>() {
                readiness.clear();
            }
            if let Some(host) = app.try_state::<RuntimeHost>()
                && host.exit.load(Ordering::Acquire) != 2
            {
                // Dock Quit can enter AppKit termination without a menu event.
                host.exit.store(1, Ordering::Release);
                if let Err(error) = tauri::async_runtime::block_on(host.service.shutdown()) {
                    eprintln!("Core shutdown did not settle: {error:?}");
                }
                if let Some(publisher) = host.publisher.lock().unwrap().take() {
                    publisher.abort();
                }
            }
        }
        _ => return false,
    }
    true
}
