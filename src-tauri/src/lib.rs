use crate::prelude::*;

mod prelude;
pub mod config;
pub mod models;
pub mod net;
pub mod version;
mod util;
pub mod dsh;
pub mod dsh_profile_dump;
mod project_dir;
mod runtime;
mod langfuse;
pub mod cloud;
mod compat;
mod ui_policy;
pub mod sso;
pub mod sync;
pub mod update;
pub mod window;
pub mod workspace;
pub mod platform;
mod tray;
mod proxy;

use crate::models::*;
use crate::dsh::*;
use crate::window::*;
use crate::platform::*;
use crate::tray::*;

// 启动期崩溃诊断：双击 exe 没有控制台，任何 panic / build 失败都会静默退出、
// 表现为"双击没反应"。这里装一个不依赖任何新 crate 的 Windows MessageBox 钩子，
// 把真实错误弹出来，并把详情写进 exe 同目录的 wall_harness_crash.log，便于排查。
#[cfg(windows)]
mod crash {
    use std::os::windows::ffi::OsStrExt;
    use std::ptr::null_mut;

    extern "system" {
        fn MessageBoxW(
            hWnd: *mut std::ffi::c_void,
            lpText: *const u16,
            lpCaption: *const u16,
            uType: u32,
        ) -> i32;
    }

    fn wide(s: &str) -> Vec<u16> {
        std::ffi::OsStr::new(s)
            .encode_wide()
            .chain(std::iter::once(0))
            .collect()
    }

    pub fn report(title: &str, body: &str) {
        // 把详情落盘到 exe 同目录，事后也能查看
        if let Ok(exe) = std::env::current_exe() {
            if let Some(dir) = exe.parent() {
                let _ = std::fs::write(dir.join("wall_harness_crash.log"), body);
            }
        }
        let caption = wide(title);
        let text = wide(body);
        unsafe {
            // 0x10 = MB_ICONERROR
            MessageBoxW(null_mut(), text.as_ptr(), caption.as_ptr(), 0x10);
        }
    }
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    // 任何 panic（含 .build().expect(...) 的启动失败）都弹窗并写日志
    std::panic::set_hook(Box::new(|info| {
        let payload = if let Some(s) = info.payload().downcast_ref::<String>() {
            s.clone()
        } else if let Some(s) = info.payload().downcast_ref::<&str>() {
            s.to_string()
        } else {
            "<未知 panic 类型>".to_string()
        };
        let location = info.location().map(|l| l.to_string()).unwrap_or_default();
        let msg = format!(
            "Wall Harness Desk 启动失败\n\n位置: {location}\n\n{payload}\n\n（崩溃详情已写入 exe 同目录 wall_harness_crash.log）"
        );
        #[cfg(windows)]
        crash::report("Wall Harness Desk · 启动失败", &msg);
        #[cfg(not(windows))]
        eprintln!("{msg}");
    }));

    let state = HarnessState {
        lifecycle: Arc::new(Mutex::new(())),
        child: Arc::new(Mutex::new(None)),
        port: Arc::new(AtomicU16::new(0)),
        proxy_port: Arc::new(AtomicU16::new(0)),
        memory_saver: Arc::new(AtomicBool::new(true)),
        keep_alive_after_window_destroy: Arc::new(AtomicBool::new(false)),
        main_window_recreating: Arc::new(AtomicBool::new(false)),
        dsh_path: Arc::new(Mutex::new(None)),
        web_token: Arc::new(Mutex::new(None)),
        web_server_announced: Arc::new(AtomicBool::new(false)),
        harness_epoch: Arc::new(AtomicU64::new(0)),
        logs: Arc::new(Mutex::new(VecDeque::new())),
        last_error: Arc::new(Mutex::new(None)),
        last_exit_code: Arc::new(Mutex::new(None)),
        last_event_at: Arc::new(AtomicI64::new(0)),
        runtime_installing: Arc::new(AtomicBool::new(false)),
        runtime_message: Arc::new(Mutex::new(String::new())),
        app_update_installing: Arc::new(AtomicBool::new(false)),
        // 本次进程内已发过系统通知的更新版本号，避免定时检查反复打扰用户。
        last_update_notice: Arc::new(Mutex::new(String::new())),
        notify_enabled: Arc::new(AtomicBool::new(true)),
        notify_task_completed: Arc::new(AtomicBool::new(true)),
        notify_interaction: Arc::new(AtomicBool::new(true)),
        pending_attention: Arc::new(AtomicI64::new(0)),
        language: Arc::new(Mutex::new("zh".to_string())),
        auto_started_dsh: Arc::new(AtomicBool::new(false)),
        stop_requested: Arc::new(AtomicBool::new(false)),
        intentional_stop_pid: Arc::new(AtomicU64::new(0)),
        consecutive_crashes: Arc::new(AtomicU16::new(0)),
        safe_mode: Arc::new(AtomicBool::new(false)),
        safe_mode_auto: Arc::new(AtomicBool::new(false)),
        active_profile: Arc::new(Mutex::new("web".to_string())),
        running_profile: Arc::new(Mutex::new(String::new())),
        active_workspace: Arc::new(Mutex::new(String::new())),
        last_profile_is_web: Arc::new(AtomicBool::new(true)),
        last_stderr: Arc::new(Mutex::new(String::new())),
        app_start_time: Arc::new(std::sync::atomic::AtomicI64::new(
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_millis() as i64)
                .unwrap_or(0),
        )),
        close_reported: Arc::new(AtomicBool::new(false)),
    };

    tauri::Builder::default()
        .plugin(tauri_plugin_single_instance::init(|app, _argv, _cwd| {
            show_main_window(app);
        }))
        .plugin(tauri_plugin_opener::init())
        .plugin(tauri_plugin_notification::init())
        .manage(state)
        .setup(|app| {
            // 载入 OIDC 登录态并启动静默刷新：必须在遥测/自动更新等云端请求之前完成，
            // 否则首帧请求会拿到空的 access_token。
            sso::init(app.handle());
            setup_app_menu(app)?;
            // 启动应用内同源代理：desk 走 /desk/，dsh 走同源根 /，使内嵌 dsh 的
            // 鉴权 cookie 为第一方、不再被当第三方拦截。
            let proxy_port = proxy::spawn_proxy(app.handle())
                .map_err(|e| std::io::Error::new(std::io::ErrorKind::Other, e))?;
            // 把代理端口写入共享状态，供窗口重建路径（托盘/Dock 重开）复用，
            // 这样 create_main_window 不必每次都重新获得端口参数。
            app.state::<HarnessState>().inner().proxy_port.store(proxy_port, Ordering::Relaxed);
            let window = create_main_window(app.handle())?;
            sync_window_background(&window);
            #[cfg(feature = "tray-icon")]
            {
                let state = app.state::<HarnessState>().inner().clone();
                setup_tray(app, &state)?;
            }
            spawn_task_watcher(app.handle().clone(), app.state::<HarnessState>().inner().clone());
            spawn_crash_supervisor(app.handle().clone(), app.state::<HarnessState>().inner().clone());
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
            // 遥测会话：启动上报(LOGIN)+启动埋点+定时心跳(HEARTBEAT)。失败仅记录，不阻塞。
            {
                let app_handle = app.handle().clone();
                tauri::async_runtime::spawn(async move {
                    cloud::run_telemetry_session(app_handle).await;
                });
            }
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
            runtime::get_runtime_preference,
            runtime::set_runtime_preference,
            langfuse::get_langfuse_config,
            langfuse::set_langfuse_config,
            update::check_app_update,
            update::install_app_update,
            update::check_dsh_update,
            update::install_dsh_update,
            update::open_release_page,
            update::open_releases_page,
            update::get_update_source_config,
            update::save_update_source_provider,
            update::save_update_source_mirror,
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
            dsh::import_recipe,
            dsh::set_safe_mode,
            dsh::list_profiles,
            dsh::set_active_profile,
            dsh::export_config,
            dsh::list_backups,
            dsh::import_config,
            dsh::backup_dir_path,
            dsh::list_profile_plugins,
            dsh::list_installed_skills,
            dsh::uninstall_plugin,
            dsh::install_plugin,
            dsh::delete_profile,
            workspace::materialize_workspace,
            workspace::workspace_patch_path,
            workspace::log_workspace_failure,
            workspace::set_active_workspace,
            workspace::get_active_workspace,
            dsh::notify_user,
            cloud::get_cloud_config,
            cloud::save_cloud_config,
            sso::sso_get_status,
            sso::sso_bootstrap,
            sso::sso_save_config,
            sso::sso_login,
            sso::sso_login_with_password,
            sso::sso_logout,
            sso::sso_enter_guest_mode,
            sso::sso_exit_guest_mode,
            cloud::cloud_status,
            cloud::cloud_release_latest,
            cloud::cloud_release_list,
            project_dir::project_dir_status,
            project_dir::project_dir_candidates,
            project_dir::project_dir_repair,
            cloud::feedback_submit,
            cloud::feedback_list,
            cloud::feedback_detail,
            cloud::feedback_followup,
            cloud::feedback_upload_attachment,
            cloud::feedback_download_attachment,
            cloud::set_telemetry_enabled,
            cloud::set_session_report_enabled,
            cloud::cloud_capability_get,
            cloud::cloud_capability_upload,
            cloud::cloud_notice_get,
            cloud::cloud_notice_post,
            compat::compat_fix_ticket,
            compat::compat_fix_withdraw,
            compat::compat_fix_mine,
            ui_policy::ui_policy,
            cloud::get_client_context,
            cloud::download_plugin,
            sync::config_sync_upload,
            sync::config_sync_download,
            sync::get_device_id,
            util::log_debug_message,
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
                        state.stop_requested.store(true, Ordering::Release);
                        stop_harness_inner(app, &state);
                        report_close_blocking(app, state.inner());
                    }
                }
                RunEvent::Exit => {
                    let state = app.state::<HarnessState>();
                    state.stop_requested.store(true, Ordering::Release);
                    stop_harness_inner(app, &state);
                    report_close_blocking(app, state.inner());
                }
                _ => {}
            }
        });
    }

    /// 退出时尽力上报 CLOSE（携带在线时长与崩溃 stderr）。
    /// 带 `close_reported` 守卫，确保整个进程生命周期只上报一次（避免 ExitRequested
    /// 与 RunEvent::Exit 重复触发）。在独立 OS 线程里用独立 current-thread tokio
    /// runtime 阻塞最多 ~3s 发送，使退出前尽量送达——替代原先的 fire-and-forget async
    /// （后者会因进程先退出而经常丢失 CLOSE）。上报失败仅记录，绝不阻塞退出。
    fn report_close_blocking(app: &AppHandle, state: &HarnessState) {
        if state
            .close_reported
            .swap(true, std::sync::atomic::Ordering::AcqRel)
        {
            return; // 已经上报过，跳过
        }
        let app_handle = app.clone();
        let st = state.clone();
        let handle = std::thread::spawn(move || {
            if let Ok(rt) = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
            {
                rt.block_on(async {
                    let login = st
                        .app_start_time
                        .load(std::sync::atomic::Ordering::Relaxed);
                    let now = std::time::SystemTime::now()
                        .duration_since(std::time::UNIX_EPOCH)
                        .map(|d| d.as_millis() as i64)
                        .unwrap_or(0);
                    let online = if login > 0 { (now - login) / 1000 } else { 0 };
                    let exc = st
                        .last_stderr
                        .lock()
                        .ok()
                        .and_then(|g| {
                            let s = g.clone();
                            if s.trim().is_empty() {
                                None
                            } else {
                                Some(s)
                            }
                        });
                    // 总超时 3s，避免拖垮退出流程（reqwest 客户端自身超时 10s，此处先截到 3s）。
                    let _ = tokio::time::timeout(
                        std::time::Duration::from_secs(3),
                        async {
                            let _ = cloud::cloud_session_report(
                                &app_handle,
                                "CLOSE",
                                env!("CARGO_PKG_VERSION"),
                                login,
                                Some(now),
                                Some(online),
                                exc,
                            )
                            .await;
                            let _ = cloud::cloud_track(
                                &app_handle,
                                &[cloud::TrackEventInput {
                                    entry_key: "app_close".to_string(),
                                    message_id: cloud::new_message_id(),
                                    extra: Default::default(),
                                }],
                            )
                            .await;
                        },
                    )
                    .await;
                });
            }
        });
        // 主线程最多等 3s 让上报完成；超时则放弃，线程随进程退出而结束。
        let _ = handle.join();
    }



