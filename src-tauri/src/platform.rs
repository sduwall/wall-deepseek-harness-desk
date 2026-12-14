#![allow(unused_imports)] // 兄弟模块 glob 导入属有意设计，未用到的不产生告警
use crate::prelude::*;

use crate::config::*;
use crate::models::*;
use crate::net::*;
use crate::version::*;
use crate::util::*;
use crate::dsh::*;
use crate::runtime::*;
use crate::update::*;
use crate::window::*;
use crate::tray::*;

/// Windows 下 GUI 进程（无控制台）拉起控制台程序（node/npm/taskkill/powershell
/// 等）时，系统会给子进程分配一个可见的控制台窗口。统一加 CREATE_NO_WINDOW
/// 让这些后台子进程静默运行，避免启动 Harness / 安装更新时弹出黑色终端。
#[cfg(windows)]
pub(crate) fn apply_no_window(command: &mut Command) {
    use std::os::windows::process::CommandExt;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    command.creation_flags(CREATE_NO_WINDOW);
}


#[cfg(not(windows))]
pub(crate) fn apply_no_window(_command: &mut Command) {}


/// 把参数拼成一条 cmd 命令行（每个参数单独加引号）。
///
/// 注意：这条命令**不能**直接交给 cmd.exe —— std 会把内层引号转义成 `\"`，
/// 而 cmd 不认反斜杠转义。之前用它拼 `cmd /C "…npm.cmd"` 就是安装内置 dsh 失败
/// 的原因（`\"C:\…\npm.cmd\" 不是内部或外部命令`）。需要经 shell 时请用
/// `std::os::windows::process::CommandExt::raw_arg` 原样追加，并自带外层引号。
#[allow(dead_code)]
pub(crate) fn windows_command_line(program: &Path, args: &[String]) -> String {
    let quote = |value: &str| format!("\"{}\"", value.replace('"', "\\\""));
    std::iter::once(quote(&program.to_string_lossy()))
        .chain(args.iter().map(|arg| quote(arg)))
        .collect::<Vec<_>>()
        .join(" ")
}


/// Locate the .app bundle that contains the running executable so the
/// LaunchAgent can relaunch it through `/usr/bin/open -a`, which honours
/// the bundle's Info.plist (LSUIElement, activation policy, code signing).
/// Returns `None` when the binary is not inside a bundle (e.g. `cargo run`).
#[cfg(target_os = "macos")]
pub(crate) fn macos_app_bundle(executable: &Path) -> Option<PathBuf> {
    executable
        .ancestors()
        .find(|ancestor| {
            ancestor
                .extension()
                .and_then(|ext| ext.to_str())
                .is_some_and(|ext| ext.eq_ignore_ascii_case("app"))
        })
        .map(PathBuf::from)
}


/// Pick the best program argument for the LaunchAgent: the enclosing .app
/// bundle when available, otherwise the raw executable so dev builds still
/// register a launcher.
#[cfg(target_os = "macos")]
pub(crate) fn macos_login_launcher(executable: &Path) -> Option<PathBuf> {
    if let Some(bundle) = macos_app_bundle(executable) {
        return Some(bundle);
    }
    if executable.exists() {
        Some(executable.to_path_buf())
    } else {
        None
    }
}


#[cfg(target_os = "macos")]
pub(crate) fn macos_launchctl_uid() -> Option<String> {
    let output = hidden_command("/usr/bin/id").arg("-u").output().ok()?;
    if !output.status.success() {
        return None;
    }
    let uid = String::from_utf8_lossy(&output.stdout).trim().to_string();
    if uid.is_empty() {
        None
    } else {
        Some(format!("gui/{uid}"))
    }
}


#[cfg(target_os = "macos")]
pub(crate) fn macos_launchctl_run(args: &[&str]) {
    let _ = hidden_command("/bin/launchctl")
        .args(args)
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status();
}


/// Make the LaunchAgent take effect immediately so toggling the setting in
/// the UI does not require logging out and back in. macOS 11+ uses the
/// `gui/<uid>/<label>` domain with `bootout` + `bootstrap`; older releases
/// still understand `unload` + `load`. We try the modern path first and
/// silently fall back to keep dev machines on older SDKs working.
#[cfg(target_os = "macos")]
pub(crate) fn macos_launchctl_load(plist: &Path) {
    let label = "com.sduwall.wall-deepseek-harness-desk";
    let plist_arg = plist.to_string_lossy().into_owned();
    if let Some(domain) = macos_launchctl_uid() {
        macos_launchctl_run(&["bootout", &format!("{domain}/{label}")]);
        if hidden_command("/bin/launchctl")
            .args(["bootstrap", &domain, &plist_arg])
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .map(|status| status.success())
            .unwrap_or(false)
        {
            return;
        }
    }
    macos_launchctl_run(&["unload", &plist_arg]);
    macos_launchctl_run(&["load", &plist_arg]);
}


#[cfg(target_os = "macos")]
pub(crate) fn macos_launchctl_unload(plist: &Path) {
    let label = "com.sduwall.wall-deepseek-harness-desk";
    let plist_arg = plist.to_string_lossy().into_owned();
    if let Some(domain) = macos_launchctl_uid() {
        macos_launchctl_run(&["bootout", &format!("{domain}/{label}")]);
    }
    macos_launchctl_run(&["unload", &plist_arg]);
}


#[tauri::command]
pub fn set_launch_at_login(enabled: bool) -> Result<(), String> {
    let executable = env::current_exe().map_err(|error| format!("获取应用路径失败：{error}"))?;

    #[cfg(target_os = "macos")]
    {
        let home = home_directory().ok_or("无法确定用户目录。")?;
        let agents = home.join("Library/LaunchAgents");
        let plist = agents.join("com.sduwall.wall-deepseek-harness-desk.plist");

        // Prefer launching the .app bundle via /usr/bin/open so launchd
        // honours the LSUIElement / activation policy the bundle declares.
        // Fall back to the raw Mach-O when the bundle can't be located (dev
        // runs via `cargo run`), matching the previous behaviour.
        let launcher = macos_login_launcher(&executable)
            .ok_or("无法定位 macOS 应用包，登录启动暂不可用。")?;

        let logs_dir = home.join("Library/Logs").join("Wall Harness Desk");
        let _ = fs::create_dir_all(&logs_dir);
        let agent_log = logs_dir.join("launchagent.log");

        if enabled {
            fs::create_dir_all(&agents)
                .map_err(|error| format!("创建登录启动目录失败：{error}"))?;
            let contents = format!(
                "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<!DOCTYPE plist PUBLIC \"-//Apple//DTD PLIST 1.0//EN\" \"http://www.apple.com/DTDs/PropertyList-1.0.dtd\">\n<plist version=\"1.0\"><dict><key>Label</key><string>com.sduwall.wall-deepseek-harness-desk</string><key>ProgramArguments</key><array><string>/usr/bin/open</string><string>-a</string><string>{}</string><string>--args</string><string>--launch-at-login</string></array><key>RunAtLoad</key><true/><key>LimitLoadToSessionType</key><string>Aqua</string><key>AssociatedBundleIdentifiers</key><array><string>com.sduwall.wall-deepseek-harness-desk</string></array><key>StandardOutPath</key><string>{}</string><key>StandardErrorPath</key><string>{}</string></dict></plist>\n",
                xml_escape(&launcher.to_string_lossy()),
                xml_escape(&agent_log.to_string_lossy()),
                xml_escape(&agent_log.to_string_lossy()),
            );
            fs::write(&plist, contents)
                .map_err(|error| format!("写入登录启动配置失败：{error}"))?;
            macos_launchctl_load(&plist);
        } else {
            macos_launchctl_unload(&plist);
            if plist.exists() {
                fs::remove_file(&plist)
                    .map_err(|error| format!("删除登录启动配置失败：{error}"))?;
            }
        }
        return Ok(());
    }

    #[cfg(target_os = "windows")]
    {
        let key = "HKCU\\Software\\Microsoft\\Windows\\CurrentVersion\\Run";
        if enabled {
            let mut reg_cmd = hidden_command("reg.exe");
            reg_cmd
                .args([
                    "ADD",
                    key,
                    "/V",
                    "WallHarnessDesk",
                    "/T",
                    "REG_SZ",
                    "/D",
                ])
                .arg(executable)
                .arg("/F")
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null());
            apply_no_window(&mut reg_cmd);
            let status = reg_cmd
                .status()
                .map_err(|error| format!("设置登录启动失败：{error}"))?;
            if !status.success() {
                return Err("设置登录启动失败。".to_string());
            }
        } else {
            let mut reg_cmd = hidden_command("reg.exe");
            reg_cmd
                .args(["DELETE", key, "/V", "WallHarnessDesk", "/F"])
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null());
            apply_no_window(&mut reg_cmd);
            let status = reg_cmd
                .status()
                .map_err(|error| format!("关闭登录启动失败：{error}"))?;
            if !status.success() && status.code() != Some(1) {
                return Err("关闭登录启动失败。".to_string());
            }
        }
        return Ok(());
    }

    #[cfg(target_os = "linux")]
    {
        let home = home_directory().ok_or("无法确定用户目录。")?;
        let autostart = home.join(".config/autostart");
        let desktop = autostart.join("wall-deepseek-harness-desk.desktop");
        if enabled {
            fs::create_dir_all(&autostart)
                .map_err(|error| format!("创建登录启动目录失败：{error}"))?;
            let contents = format!(
                "[Desktop Entry]\nType=Application\nName=Wall Harness Desk\nExec=\\\"{}\\\"\nTerminal=false\nX-GNOME-Autostart-enabled=true\n",
                executable.to_string_lossy().replace('"', "\\\"")
            );
            fs::write(&desktop, contents)
                .map_err(|error| format!("写入登录启动配置失败：{error}"))?;
        } else if desktop.exists() {
            fs::remove_file(&desktop).map_err(|error| format!("删除登录启动配置失败：{error}"))?;
        }
        return Ok(());
    }

    #[allow(unreachable_code)]
    Err("当前系统暂不支持登录时启动。".to_string())
}


#[tauri::command]
pub fn set_dock_visibility(app: AppHandle, visible: bool) -> Result<(), String> {
    #[cfg(target_os = "macos")]
    {
        app.set_dock_visibility(visible)
            .map_err(|error| error.to_string())?;
        let _ = app.show();
        if let Some(window) = app.get_webview_window("main") {
            let _ = window.show();
            let _ = window.unminimize();
            let _ = window.set_focus();
        }
        app.run_on_main_thread(activate_macos_application)
            .map_err(|error| error.to_string())?;
        let _ = app.emit("window-shown", ());
        let state = app.state::<HarnessState>();
        clear_badge(&app, state.inner());
    }
    #[cfg(not(target_os = "macos"))]
    {
        let _ = (app, visible);
    }
    Ok(())
}


#[cfg(target_os = "macos")]
pub(crate) fn apply_macos_dock_icon(_use_black_variant: bool) {
    use objc2::{AnyThread, MainThreadMarker};
    use objc2_app_kit::{NSApplication, NSImage};
    use objc2_foundation::NSData;

    let Some(marker) = MainThreadMarker::new() else {
        return;
    };
    // The legacy "blue / black" variant selector still exists in the settings
    // UI for back-compat, but the brand icon was unified to the wall icon.
    // Both variants resolve to the same asset until a second custom variant
    // ships; switching between them is now a cosmetic no-op.
    let bytes: &[u8] = include_bytes!("../assets/wall-icon-1024.png");
    let data = NSData::with_bytes(bytes);
    let Some(image) = NSImage::initWithData(NSImage::alloc(), &data) else {
        return;
    };
    let application = NSApplication::sharedApplication(marker);
    unsafe { application.setApplicationIconImage(Some(&image)); }
}


#[tauri::command]
pub fn set_dock_icon_variant(app: AppHandle, variant: String) -> Result<(), String> {
    let use_black_variant = match variant.as_str() {
        "blue" => false,
        "black" => true,
        _ => return Err("不支持的 Dock 图标样式。".to_string()),
    };

    #[cfg(target_os = "macos")]
    app.run_on_main_thread(move || apply_macos_dock_icon(use_black_variant))
        .map_err(|error| error.to_string())?;

    #[cfg(not(target_os = "macos"))]
    {
        let _ = (app, use_black_variant);
    }
    Ok(())
}


#[cfg(target_os = "macos")]
pub(crate) fn activate_macos_application() {
    use objc2::MainThreadMarker;
    use objc2_app_kit::{NSApplication, NSApplicationActivationOptions, NSRunningApplication};
    use objc2_foundation::NSProcessInfo;

    let Some(marker) = MainThreadMarker::new() else {
        return;
    };
    let application = NSApplication::sharedApplication(marker);
    application.unhide(None);
    // `NSApplication.activate` 是 macOS 14+ 才引入的 selector；在 macOS 12/13
    // 上直接调用会触发 unrecognized selector 崩溃（- [TaoApp activate]）。
    // 旧系统走仍可用（仅标记废弃）的 activateIgnoringOtherApps:。
    let version = NSProcessInfo::processInfo().operatingSystemVersion();
    if version.majorVersion >= 14 {
        application.activate();
    } else {
        application.activateIgnoringOtherApps(true);
    }
    let running = NSRunningApplication::currentApplication();
    let _ = running.activateWithOptions(NSApplicationActivationOptions::ActivateAllWindows);
}


/// Fire-and-forget boot-time launch of the Harness backend so the user lands
/// on a running instance even when the frontend bootstrap races with the
/// `setup` hook (e.g. when the app is launched at login before the webview
/// finishes mounting). The lifecycle mutex in `start_harness_inner`
/// serialises this with the front-end `startHarness` call, so duplicate
/// attempts are no-ops rather than double-spawns. No-op when the bundled
/// runtime has not been installed yet — the front-end install flow handles
/// that case.
pub(crate) fn auto_start_harness(app: AppHandle, state: HarnessState) {
    tauri::async_runtime::spawn(async move {
        tokio::time::sleep(Duration::from_millis(1500)).await;
        if state.auto_started_dsh.swap(true, Ordering::AcqRel) {
            return;
        }
        // 登录自启属于用户意图的启动：复位受控停止标记与崩溃计数，
        // 让冷启动后若发生崩溃也能被自愈守护拉起。
        state.stop_requested.store(false, Ordering::Release);
        state.consecutive_crashes.store(0, Ordering::Release);
        if snapshot(&state).running {
            return;
        }
        if dsh_command(&app).is_none() {
            return;
        }
        let _ = start_harness_inner(&app, &state).await;
    });
}

