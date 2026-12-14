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
use crate::platform::*;

pub(crate) fn setup_app_menu<R: tauri::Runtime>(app: &mut tauri::App<R>) -> tauri::Result<()> {
    let zoom_in = MenuItem::with_id(app, "zoom-in", "放大", true, Some("CmdOrCtrl+="))?;
    let zoom_out = MenuItem::with_id(app, "zoom-out", "缩小", true, Some("CmdOrCtrl+-"))?;
    let zoom_reset =
        MenuItem::with_id(app, "zoom-reset", "恢复默认大小", true, Some("CmdOrCtrl+0"))?;
    // 设置原先只能从托盘菜单进（窗口里没有任何入口），工具栏里直接放一项。
    let settings = MenuItem::with_id(app, "app-settings", "设置…", true, Some("CmdOrCtrl+,"))?;

    // Keep the standard macOS menu (App/File/Edit/View/Window/Help). The Edit
    // submenu is what routes Cmd+C / Cmd+V / Cmd+X keyboard shortcuts to the
    // WebView; replacing the whole menu bar with only the zoom submenu removed
    // it and broke copy/paste/cut shortcuts (right-click paste still worked
    // because it is handled by the WebView itself).
    let menu = tauri::menu::Menu::default(app.handle())?;

    // Add the zoom items to the existing "View" submenu on macOS, or append a
    // dedicated "查看" submenu on platforms that have no default View menu.
    let mut appended = false;
    for item in menu.items()? {
        if let MenuItemKind::Submenu(submenu) = item {
            if submenu.text()? == "View" {
                submenu.append_items(&[&zoom_in, &zoom_out, &zoom_reset])?;
                appended = true;
                break;
            }
        }
    }
    if !appended {
        let view = SubmenuBuilder::new(app, "查看")
            .items(&[&zoom_in, &zoom_out, &zoom_reset])
            .build()?;
        menu.append(&view)?;
    }
    menu.append(&settings)?;

    app.set_menu(menu)?;
    Ok(())
}


#[cfg(feature = "tray-icon")]
pub(crate) fn tray_menu_label(lang: &str, id: &str) -> &'static str {
    match (lang, id) {
        ("en", "show") => "Open Window",
        ("en", "settings") => "Settings…",
        ("en", "start") => "Start Harness",
        ("en", "restart") => "Restart Harness",
        ("en", "stop") => "Stop Harness",
        ("en", "logs") => "Open Run Logs",
        ("en", "recipes") => "Recipe Plaza…",
        ("en", "plugins") => "Plugin Center…",
        ("en", "capability") => "Capability Analytics…",
        ("en", "check-app") => "Check for App Updates…",
        ("en", "check-dsh") => "Check for Bundled dsh Updates…",
        ("en", "quit") => "Quit Wall Harness Desk",
        (_, "show") => "打开窗口",
        (_, "settings") => "设置…",
        (_, "start") => "启动 Harness",
        (_, "restart") => "重启 Harness",
        (_, "stop") => "停止 Harness",
        (_, "logs") => "打开运行日志",
        (_, "recipes") => "配方广场…",
        (_, "plugins") => "插件中心…",
        (_, "capability") => "能力生态分析…",
        (_, "check-app") => "检查 App 更新…",
        (_, "check-dsh") => "检查内置 dsh 更新…",
        (_, "quit") => "退出 Wall Harness Desk",
        // All known ids are handled above; the fallback is unreachable.
        (_, _) => "",
    }
}


#[cfg(feature = "tray-icon")]
pub(crate) fn build_tray<R: tauri::Runtime>(app: &AppHandle<R>, lang: &str) -> tauri::Result<()> {
    let show = MenuItem::with_id(app, "show", tray_menu_label(lang, "show"), true, None::<&str>)?;
    let settings = MenuItem::with_id(app, "settings", tray_menu_label(lang, "settings"), true, None::<&str>)?;
    let start = MenuItem::with_id(app, "start", tray_menu_label(lang, "start"), true, None::<&str>)?;
    let restart = MenuItem::with_id(app, "restart", tray_menu_label(lang, "restart"), true, None::<&str>)?;
    let stop = MenuItem::with_id(app, "stop", tray_menu_label(lang, "stop"), true, None::<&str>)?;
    let logs = MenuItem::with_id(app, "logs", tray_menu_label(lang, "logs"), true, None::<&str>)?;
    let recipes = MenuItem::with_id(app, "recipes", tray_menu_label(lang, "recipes"), true, None::<&str>)?;
    let plugins = MenuItem::with_id(app, "plugins", tray_menu_label(lang, "plugins"), true, None::<&str>)?;
    let capability = MenuItem::with_id(app, "capability", tray_menu_label(lang, "capability"), true, None::<&str>)?;
    let check_app = MenuItem::with_id(app, "check-app", tray_menu_label(lang, "check-app"), true, None::<&str>)?;
    let check_dsh = MenuItem::with_id(app, "check-dsh", tray_menu_label(lang, "check-dsh"), true, None::<&str>)?;
    let quit = MenuItem::with_id(app, "quit", tray_menu_label(lang, "quit"), true, None::<&str>)?;
    let menu = MenuBuilder::new(app)
        .items(&[
            &show, &settings, &start, &restart, &stop, &logs, &recipes, &plugins, &capability, &check_app, &check_dsh, &quit,
        ])
        .build()?;

    // macOS renders the tray icon as a template (monochrome silhouette), which
    // needs a transparent single-color glyph — use the extracted white "wall"
    // wordmark. Windows and Linux show the tray icon as-is, so use the full
    // color wall icon.
    let icon_bytes: &[u8] = if cfg!(target_os = "macos") {
        include_bytes!("../assets/statusbar_wall_mono@2x.png")
    } else {
        include_bytes!("../assets/statusbar_wall@2x.png")
    };
    let icon = tauri::image::Image::from_bytes(icon_bytes)?;

    TrayIconBuilder::with_id("main-tray")
        .menu(&menu)
        .tooltip("Wall Harness Desk")
        // tauri 2.13 起 icon_templated 内部已按平台处理：macOS 作为模板图标，
        // Windows/Linux 按普通彩色图标绘制，无需再调用已弃用的 icon_as_template。
        .icon_templated(icon)
        .show_menu_on_left_click(false)
        .on_menu_event(|app, event| match event.id().as_ref() {
            "show" => show_main_window(app),
            "settings" => {
                show_main_window(app);
                let _ = app.emit("open-settings", ());
            }
            "start" => {
                show_main_window(app);
                let _ = app.emit("start-harness", ());
            }
            "restart" => {
                show_main_window(app);
                let _ = app.emit("restart-harness", ());
            }
            "stop" => {
                show_main_window(app);
                let _ = app.emit("stop-harness", ());
            }
            "logs" => {
                show_main_window(app);
                let _ = app.emit("open-logs", ());
            }
            "recipes" => {
                show_main_window(app);
                let _ = app.emit("open-recipes", ());
            }
            // 菜单已合并为「插件中心」，但保留旧事件 id 以兼容外部/旧版入口：
            // 前端分别定位到「已安装」与「市场」tab。
            "plugins" => {
                show_main_window(app);
                let _ = app.emit("open-plugins", ());
            }
            "capability" => {
                show_main_window(app);
                let _ = app.emit("open-capability", ());
            }
            "market" => {
                show_main_window(app);
                let _ = app.emit("open-market", ());
            }
            "check-app" => {
                show_main_window(app);
                let _ = app.emit("check-app-update", ());
            }
            "check-dsh" => {
                show_main_window(app);
                let _ = app.emit("check-dsh-update", ());
            }
            "quit" => app.exit(0),
            _ => {}
        })
        .on_tray_icon_event(|tray, event| {
            if let TrayIconEvent::Click {
                button: MouseButton::Left,
                ..
            } = event
            {
                show_main_window(tray.app_handle());
            }
        })
        .build(app)?;
    Ok(())
}


#[cfg(feature = "tray-icon")]
pub(crate) fn setup_tray<R: tauri::Runtime>(app: &mut tauri::App<R>, state: &HarnessState) -> tauri::Result<()> {
    build_tray(app.handle(), &current_language(state))
}

