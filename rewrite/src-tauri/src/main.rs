#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use std::sync::{
    Arc, Mutex,
    atomic::{AtomicU8, Ordering},
};
#[cfg(windows)]
mod windows_tray;

use flclash_tauri::{
    AppCommandService, DesktopService, app_command_handlers, forward_runtime_events_observing,
};
use tauri::{AppHandle, Manager, RunEvent, WindowEvent};

struct RuntimeHost {
    service: DesktopService,
    publisher: Mutex<Option<tauri::async_runtime::JoinHandle<()>>>,
    exit: AtomicU8,
}

fn main() {
    let safe_mode = std::env::args_os().any(|arg| arg == "--safe-mode");
    let app = app_command_handlers(tauri::Builder::default())
        .setup(move |app| {
            let data = app.path().app_config_dir()?;
            let core = std::env::current_exe()?.with_file_name(if cfg!(windows) {
                "FlClashCore.exe"
            } else {
                "FlClashCore"
            });
            let service = tauri::async_runtime::block_on(async {
                DesktopService::open(core, data, safe_mode)
            })?;
            let events = service.events();
            let handle = app.handle().clone();
            let publisher = tauri::async_runtime::spawn(async move {
                let refresh = || {
                    #[cfg(windows)]
                    let _ = handle.run_on_main_thread(windows_tray::refresh);
                };
                if let Err(error) = forward_runtime_events_observing(&handle, events, refresh).await
                {
                    eprintln!("Runtime event forwarding stopped: {error}");
                }
            });
            app.manage(Arc::new(service.clone()) as Arc<dyn AppCommandService>);
            #[cfg(windows)]
            app.manage(service.background());
            app.manage(RuntimeHost {
                service,
                publisher: Mutex::new(Some(publisher)),
                exit: AtomicU8::new(0),
            });
            #[cfg(windows)]
            windows_tray::setup(app.handle())?;
            #[cfg(not(windows))]
            tauri::WebviewWindowBuilder::from_config(app, &app.config().app.windows[0])?.build()?;
            Ok(())
        })
        .build(tauri::generate_context!())
        .expect("initialize FlClashX");

    app.run(|app, event| {
        #[cfg(windows)]
        if windows_tray::handle_event(app, &event) {
            return;
        }
        match event {
            RunEvent::WindowEvent {
                label,
                event: WindowEvent::CloseRequested { api, .. },
                ..
            } if label == "main" => {
                api.prevent_close();
                request_exit(app, 0);
            }
            RunEvent::ExitRequested { code, api, .. }
                if app.state::<RuntimeHost>().exit.load(Ordering::Acquire) != 2 =>
            {
                api.prevent_exit();
                request_exit(app, code.unwrap_or_default());
            }
            _ => {}
        }
    });
}

fn request_exit(app: &AppHandle, code: i32) {
    exit_after(app, code, async { Ok(true) });
}

fn exit_after(
    app: &AppHandle,
    code: i32,
    admitted: impl Future<Output = Result<bool, flclash_contracts::model::AppError>> + Send + 'static,
) {
    let host = app.state::<RuntimeHost>();
    if host
        .exit
        .compare_exchange(0, 1, Ordering::AcqRel, Ordering::Acquire)
        .is_err()
    {
        return;
    }
    let handle = app.clone();
    tauri::async_runtime::spawn(async move {
        let host = handle.state::<RuntimeHost>();
        let result = match admitted.await {
            Ok(true) => host.service.shutdown().await,
            Ok(false) => {
                host.exit.store(0, Ordering::Release);
                return;
            }
            Err(error) => Err(error),
        };
        match result {
            Ok(()) => {
                let publisher = host.publisher.lock().unwrap().take();
                if let Some(publisher) = publisher {
                    publisher.abort();
                    let _ = publisher.await;
                }
                host.exit.store(2, Ordering::Release);
                handle.exit(code);
            }
            Err(error) => {
                eprintln!("Core shutdown did not settle: {error:?}");
                host.exit.store(0, Ordering::Release);
            }
        }
    });
}
