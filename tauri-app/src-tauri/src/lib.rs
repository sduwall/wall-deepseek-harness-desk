use crate::prelude::*;

mod prelude;
mod config;
mod models;
mod net;
mod version;
mod util;
mod dsh;
mod runtime;
mod update;
mod window;
mod platform;
mod tray;

use crate::models::*;
use crate::dsh::*;
use crate::window::*;
use crate::platform::*;
use crate::tray::*;

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    let state = HarnessState {
        lifecycle: Arc::new(Mutex::new(())),
        child: Arc::new(Mutex::new(None)),
        port: Arc::new(AtomicU16::new(0)),
        memory_saver: Arc::new(AtomicBool::new(true)),
        keep_alive_after_window_destroy: Arc::new(AtomicBool::new(false)),
        main_window_recreating: Arc::new(AtomicBool::new(false)),
        dsh_path: Arc::new(Mutex::new(None)),
        web_token: Arc::new(Mutex::new(None)),
        logs: Arc::new(Mutex::new(VecDeque::new())),
        last_error: Arc::new(Mutex::new(None)),
        last_exit_code: Arc::new(Mutex::new(None)),
        last_event_at: Arc::new(AtomicI64::new(0)),
        runtime_installing: Arc::new(AtomicBool::new(false)),
        runtime_message: Arc::new(Mutex::new(String::new())),
        app_update_installing: Arc::new(AtomicBool::new(false)),
        notify_enabled: Arc::new(AtomicBool::new(true)),
        notify_task_completed: Arc::new(AtomicBool::new(true)),
        notify_interaction: Arc::new(AtomicBool::new(true)),
        pending_attention: Arc::new(AtomicI64::new(0)),
        language: Arc::new(Mutex::new("zh".to_string())),
        auto_started_dsh: Arc::new(AtomicBool::new(false)),
    };

    tauri::Builder::default()
        .plugin(tauri_plugin_single_instance::init(|app, _argv, _cwd| {
            show_main_window(app);
        }))
        .plugin(tauri_plugin_opener::init())
        .plugin(tauri_plugin_notification::init())
        .manage(state)
        .setup(|app| {
            setup_app_menu(app)?;
            let window = create_main_window(app.handle())?;
            sync_window_background(&window);
            #[cfg(feature = "tray-icon")]
            {
                let state = app.state::<HarnessState>().inner().clone();
                setup_tray(app, &state)?;
            }
            spawn_task_watcher(app.handle().clone(), app.state::<HarnessState>().inner().clone());
            // Rust-side safety net: when the app is launched at login (or
            // any cold boot where the webview might lose the race to the
            // front-end bootstrap), kick off Harness so the user lands on
            // a running instance. `start_harness_inner` is idempotent under
            // the lifecycle mutex, so the front-end bootstrap remains the
            // primary path and this only fills in when it has not run yet.
            auto_start_harness(
                app.handle().clone(),
                app.state::<HarnessState>().inner().clone(),
            );
            Ok(())
        })
        .on_menu_event(|app, event| match event.id().as_ref() {
            "zoom-in" => {
                let _ = app.emit("zoom-in", ());
            }
            "zoom-out" => {
                let _ = app.emit("zoom-out", ());
            }
            "zoom-reset" => {
                let _ = app.emit("zoom-reset", ());
            }
            _ => {}
        })
        .on_window_event(|window, event| {
            if let WindowEvent::CloseRequested { api, .. } = event {
                api.prevent_close();
                let state = window.app_handle().state::<HarnessState>();
                if hidden_window_action(state.memory_saver.load(Ordering::Acquire))
                    == HiddenWindowAction::DestroyWebview
                {
                    // Removing the Harness iframe does not destroy the shared
                    // WebKit WebContent process. Destroy the main WebView so
                    // its renderer can actually release its accumulated heap;
                    // the tray remains alive and recreates it on next show.
                    state
                        .keep_alive_after_window_destroy
                        .store(true, Ordering::Release);
                    if let Err(error) = window.destroy() {
                        state
                            .keep_alive_after_window_destroy
                            .store(false, Ordering::Release);
                        eprintln!("销毁主 WebView 失败：{error}");
                        let _ = window.hide();
                        let _ = window.app_handle().emit("window-hidden", ());
                    }
                } else {
                    // The app keeps running in the tray after the window
                    // closes when the memory saver is disabled.
                    let _ = window.hide();
                    let _ = window.app_handle().emit("window-hidden", ());
                }
            } else if let WindowEvent::ThemeChanged(theme) = event {
                let _ = window.set_background_color(Some(window_background_color(*theme)));
            } else if let WindowEvent::Focused(true) = event {
                // The user is back — clear the attention badge and let the
                // shell reload the Harness page if it was unloaded on unfocus.
                let state = window.app_handle().state::<HarnessState>();
                clear_badge(window.app_handle(), state.inner());
                let _ = window.app_handle().emit("window-focused", ());
            } else if let WindowEvent::Focused(false) = event {
                // The window is visible but no longer active; the shell may
                // choose to release the Harness page after a delay.
                let _ = window.app_handle().emit("window-unfocused", ());
            }
        })
        .invoke_handler(tauri::generate_handler![
            dsh::harness_status,
            runtime::runtime_status,
            runtime::install_runtime,
            update::check_app_update,
            update::install_app_update,
            update::check_dsh_update,
            update::install_dsh_update,
            update::open_release_page,
            update::open_releases_page,
            update::open_runtime_directory,
            update::open_logs_directory,
            platform::set_launch_at_login,
            dsh::start_harness,
            dsh::restart_harness,
            dsh::stop_harness,
            dsh::harness_logs,
            dsh::clear_harness_logs,
            window::window_minimize,
            window::window_toggle_maximize,
            window::window_hide,
            window::window_start_dragging,
            dsh::set_memory_saver,
            platform::set_dock_visibility,
            platform::set_dock_icon_variant,
            dsh::set_notification_prefs,
            dsh::notification_prefs,
            dsh::set_language,
        ])
        .build(tauri::generate_context!())
        .expect("error while building tauri application")
        .run(|app, event| {
            #[cfg(target_os = "macos")]
            if matches!(&event, RunEvent::Reopen { .. }) {
                show_main_window(app);
            }

            match event {
                RunEvent::ExitRequested { api, code, .. } => {
                    let state = app.state::<HarnessState>();
                    if code.is_none()
                        && state
                            .keep_alive_after_window_destroy
                            .load(Ordering::Acquire)
                    {
                        // Destroying the only window would otherwise terminate
                        // the event loop. Keep the tray resident until the user
                        // explicitly chooses Quit or uses the app's real exit
                        // action.
                        api.prevent_exit();
                    } else {
                        state
                            .keep_alive_after_window_destroy
                            .store(false, Ordering::Release);
                        stop_harness_inner(app, &state);
                    }
                }
                RunEvent::Exit => {
                    let state = app.state::<HarnessState>();
                    stop_harness_inner(app, &state);
                }
                _ => {}
            }
        });
}



#[cfg(test)] mod tests;


