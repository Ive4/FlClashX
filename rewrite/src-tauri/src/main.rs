#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use std::sync::{
    Arc, Mutex,
    atomic::{AtomicU8, Ordering},
};
#[cfg(any(target_os = "macos", test))]
#[cfg_attr(
    not(target_os = "macos"),
    allow(dead_code, reason = "compile-check shared Tauri APIs in test builds")
)]
mod macos_window;
#[cfg(windows)]
mod windows_activation;
#[cfg(windows)]
mod windows_tray;

use flclash_tauri::{
    AppCommandService, DesktopService, HomeAdmission, LockedHome, app_command_handlers,
};
use tauri::{AppHandle, Manager, RunEvent, WindowEvent};

struct RuntimeHost {
    service: DesktopService,
    publisher: Mutex<Option<tauri::async_runtime::JoinHandle<()>>>,
    exit: AtomicU8,
    #[cfg(windows)]
    activation: Mutex<Option<tauri::async_runtime::JoinHandle<()>>>,
    #[cfg(windows)]
    _power_notifications: Option<flclash_platform_windows::PowerNotifications>,
}

struct Startup {
    home: LockedHome,
    #[cfg(windows)]
    activation: Option<windows_activation::Listener>,
}

fn main() -> std::process::ExitCode {
    #[cfg(windows)]
    if let Some(result) = flclash_platform_windows::proxy_recovery_command() {
        return match result {
            Ok(()) => std::process::ExitCode::SUCCESS,
            Err(error) => {
                eprintln!("Windows proxy recovery failed: {error}");
                std::process::ExitCode::FAILURE
            }
        };
    }
    match launch() {
        Ok(()) => std::process::ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("Cannot launch FlClashX: {error}");
            std::process::ExitCode::FAILURE
        }
    }
}

fn launch() -> Result<(), Box<dyn std::error::Error>> {
    let safe_mode = std::env::args_os().any(|arg| arg == "--safe-mode");
    let app = app_command_handlers(tauri::Builder::default())
        .setup(move |app| {
            let startup = app
                .state::<Mutex<Option<Startup>>>()
                .lock()
                .unwrap()
                .take()
                .expect("startup ownership");
            let core = std::env::current_exe()?.with_file_name(if cfg!(windows) {
                "FlClashCore.exe"
            } else {
                "FlClashCore"
            });
            let service = tauri::async_runtime::block_on(async {
                DesktopService::open_native(core, startup.home, safe_mode).await
            })?;
            #[cfg(windows)]
            let power_notifications = if safe_mode {
                None
            } else {
                match service.windows_power_notifications() {
                    Ok(notifications) => Some(notifications),
                    Err(error) => {
                        eprintln!("Cannot register Windows power notifications: {error}");
                        None
                    }
                }
            };
            let events = service.events();
            match service.admit_startup_connection() {
                Ok(Some(start)) => {
                    tauri::async_runtime::spawn(async move {
                        if let Err(error) = start.await {
                            eprintln!("Automatic connection failed: {:?}", error.code);
                        }
                    });
                }
                Ok(None) => {}
                Err(error) => eprintln!("Cannot request automatic connection: {:?}", error.code),
            }
            let handle = app.handle().clone();
            let publisher = tauri::async_runtime::spawn(async move {
                #[cfg(windows)]
                let result = windows_tray::publish(&handle, events).await;
                #[cfg(not(windows))]
                let result = flclash_tauri::forward_runtime_events(&handle, events).await;
                if let Err(error) = result {
                    eprintln!("Runtime event forwarding stopped: {error}");
                }
            });
            app.manage(Arc::new(service.clone()) as Arc<dyn AppCommandService>);
            #[cfg(any(windows, target_os = "macos"))]
            app.manage(service.background());
            app.manage(RuntimeHost {
                service,
                publisher: Mutex::new(Some(publisher)),
                exit: AtomicU8::new(0),
                #[cfg(windows)]
                activation: Mutex::default(),
                #[cfg(windows)]
                _power_notifications: power_notifications,
            });
            #[cfg(windows)]
            {
                windows_tray::setup(app.handle())?;
                if let Some(mut listener) = startup.activation {
                    let handle = app.handle().clone();
                    let worker = tauri::async_runtime::spawn(async move {
                        if let Err(error) = listener
                            .serve(|reply| windows_tray::activate(&handle, reply))
                            .await
                        {
                            eprintln!("Repeat-launch listener stopped: {error}");
                        }
                    });
                    *app.state::<RuntimeHost>().activation.lock().unwrap() = Some(worker);
                }
            }
            #[cfg(target_os = "macos")]
            macos_window::setup(app.handle())?;
            #[cfg(not(any(windows, target_os = "macos")))]
            {
                let readiness = flclash_tauri::ViewerReadiness::default();
                readiness.opened_local();
                app.manage(readiness.clone());
                let builder =
                    tauri::WebviewWindowBuilder::from_config(app, &app.config().app.windows[0])?;
                flclash_tauri::with_editor_pages(builder, readiness, None).build()?;
            }
            Ok(())
        })
        .build(tauri::generate_context!())?;
    let home = match LockedHome::acquire(&app.path().app_config_dir()?)? {
        HomeAdmission::Owned(owner) => owner,
        HomeAdmission::Busy(path) => {
            #[cfg(windows)]
            tauri::async_runtime::block_on(windows_activation::activate(&path, safe_mode))?;
            #[cfg(not(windows))]
            return Err(std::io::Error::new(
                std::io::ErrorKind::AlreadyExists,
                format!("Data directory already in use: {}", path.display()),
            )
            .into());
            #[cfg(windows)]
            return Ok(());
        }
    };
    #[cfg(windows)]
    let activation =
        tauri::async_runtime::block_on(async { windows_activation::Listener::optional(&home) });
    app.manage(Mutex::new(Some(Startup {
        home,
        #[cfg(windows)]
        activation,
    })));

    app.run(|app, event| {
        #[cfg(windows)]
        if windows_tray::handle_event(app, &event) {
            return;
        }
        #[cfg(target_os = "macos")]
        if macos_window::handle_event(app, &event) {
            return;
        }
        match event {
            #[cfg(not(any(windows, target_os = "macos")))]
            RunEvent::WindowEvent {
                label,
                event: WindowEvent::Destroyed,
                ..
            } if label == "main" => app.state::<flclash_tauri::ViewerReadiness>().clear(),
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
    Ok(())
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
                #[cfg(windows)]
                {
                    let activation = host.activation.lock().unwrap().take();
                    if let Some(activation) = activation {
                        activation.abort();
                        let _ = activation.await;
                    }
                }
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
