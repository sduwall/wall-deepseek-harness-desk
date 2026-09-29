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
use crate::platform::*;
use crate::tray::*;

#[tauri::command]
pub fn window_minimize(window: WebviewWindow) -> Result<(), String> {
    window.minimize().map_err(|error| error.to_string())
}


#[tauri::command]
pub fn window_toggle_maximize(window: WebviewWindow) -> Result<bool, String> {
    if window.is_maximized().map_err(|error| error.to_string())? {
        window.unmaximize().map_err(|error| error.to_string())?;
    } else {
        window.maximize().map_err(|error| error.to_string())?;
    }
    window.is_maximized().map_err(|error| error.to_string())
}


#[tauri::command]
pub fn window_hide(window: WebviewWindow) -> Result<(), String> {
    window.hide().map_err(|error| error.to_string())
}


#[tauri::command]
pub fn window_start_dragging(window: WebviewWindow) -> Result<(), String> {
    window.start_dragging().map_err(|error| error.to_string())
}


#[cfg(target_os = "macos")]
pub(crate) fn main_window_webview_configuration() -> Retained<WKWebViewConfiguration> {
    let marker = objc2::MainThreadMarker::new()
        .expect("WKWebView configuration must be created on the main thread");
    let config = unsafe { WKWebViewConfiguration::new(marker) };
    let display_name = NSString::from_str("Wall Harness Desk");

    // macOS labels the separate WebKit content process with the page origin by
    // default. Set its process display name so Activity Monitor attributes it
    // to the host application instead of showing tauri://localhost.
    unsafe {
        config.setValue_forKey(
            Some(display_name.as_ref()),
            ns_string!("processDisplayName"),
        );
    }
    config
}


pub(crate) fn create_main_window<R: tauri::Runtime>(
    app: &AppHandle<R>,
) -> tauri::Result<WebviewWindow<R>> {
    // 代理端口来自共享状态（启动期写入），窗口重建路径也能复用，无需重新传参。
    let proxy_port = app.state::<HarnessState>().inner().proxy_port.load(Ordering::Relaxed);
    let main_url = format!("http://127.0.0.1:{proxy_port}/desk/");
    let _ = log_debug(format!("[window] create_main_window proxy_port={proxy_port} url={main_url}"));

    // 主界面经应用内同源代理加载：desk 挂在 /desk/，dsh 挂在同源根 /（由代理反代）。
    // 这样 iframe 与主窗口同源，dsh 的 SameSite=Strict 鉴权 cookie 为第一方，不再 401。
    // 注意：Tauri 2 的 WebviewWindowBuilder 没有 .url() setter；之前用 from_config 修改
    // WindowConfig.url 后发现 webview 实际仍加载 about:blank。这里改用 WebviewWindowBuilder::new
    // 直接传入 URL，并手动套用 tauri.conf.json 中的窗口属性，保证初始 URL 一定生效。
    let proxy_url = tauri::WebviewUrl::External(
        main_url
            .parse()
            .expect("代理地址应为合法 URL"),
    );
    let builder = WebviewWindowBuilder::new(app, "main", proxy_url)
        .title("Wall Harness Desk")
        .inner_size(1280.0, 820.0)
        .min_inner_size(960.0, 600.0)
        .center()
        .decorations(true)
        .transparent(false)
        .shadow(true)
        .resizable(true)
        .visible(true)
        .focused(true);

    #[cfg(target_os = "macos")]
    let builder = builder
        .title_bar_style(TitleBarStyle::Transparent)
        .hidden_title(true)
        .with_webview_configuration(main_window_webview_configuration());

    // 品牌图标在 Harness 页面里替换：把内嵌的 wall 图标 data URI 填进脚本模板。
    let brand_script = HARNESS_BRAND_SCRIPT.replace("__WALL_LOGO_B64__", WALL_LOGO_B64.trim());
    let builder = builder
        .initialization_script_for_all_frames(LEGACY_WEBKIT_POLYFILL)
        .initialization_script_for_all_frames(brand_script)
        // Harness 后端只跑在本机回环地址（http://127.0.0.1:{port}）。Windows 下的 WebView2
        // 走系统代理（WinHTTP/IE 设置），即便“代理绕过列表”里写了 127.* ，Chromium 仍可能把
        // 回环地址交给代理，导致 iframe 加载 127.0.0.1:{port} 报“连接被拒”。
        // WebView 只承载本地内容、本就不需要代理，直接禁用其代理即可直连。
        //
        // 注意：不要在这里追加 --disable-breakpad / --disable-crash-reporter 等崩溃上报禁用项。
        // 曾排查过 “Error launching CrashSender.exe”：其并非 Chromium 崩溃上报触发，而是第三方
        // 输入法（微信输入法 wetype_tip_core.dll + CrashRpt1500.dll，经 TSF 注入）抢占异常处理
        // 后找不到自身上报器所致；这些参数压不住它，反而会绕过 Chromium 自身的崩溃诊断。
        .additional_browser_args("--no-proxy-server");
    let window = builder.build()?;
    sync_window_background(&window);

    // 调试：记录 webview 加载事件，便于定位黑屏/白屏。
    let _ = window.listen("tauri://load-start", |_: tauri::Event| {
        let _ = log_debug("[webview] load-start".to_string());
    });
    let _ = window.listen("tauri://load-stop", |_: tauri::Event| {
        let _ = log_debug("[webview] load-stop".to_string());
    });
    let _ = window.listen("tauri://error", |_: tauri::Event| {
        let _ = log_debug("[webview] load-error".to_string());
    });

    // 调试：启动后 2s/5s 抓取 webview 当前 URL/title，写入日志。
    let diag_app = app.clone();
    tauri::async_runtime::spawn(async move {
        for delay in [2000u64, 5000u64] {
            tokio::time::sleep(Duration::from_millis(delay)).await;
            if let Some(w) = diag_app.get_webview_window("main") {
                let url = w.url().map(|u| u.to_string()).unwrap_or_else(|e| format!("err:{e}"));
                let title = w.title().unwrap_or_default();
                let _ = log_debug(format!("[webview] diag after {delay}ms url={url} title={title}"));
            } else {
                let _ = log_debug("[webview] diag: main window not found".to_string());
            }
        }
    });

    Ok(window)
}


pub(crate) fn window_background_color(theme: Theme) -> Color {
    if matches!(theme, Theme::Dark) {
        Color(28, 28, 30, 255)
    } else {
        Color(245, 245, 247, 255)
    }
}


pub(crate) fn sync_window_background<R: tauri::Runtime>(window: &WebviewWindow<R>) {
    let Ok(theme) = window.theme() else {
        return;
    };
    let _ = window.set_background_color(Some(window_background_color(theme)));
}


#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum HiddenWindowAction {
    DestroyWebview,
    Hide,
}


pub(crate) fn hidden_window_action(memory_saver: bool) -> HiddenWindowAction {
    if memory_saver {
        HiddenWindowAction::DestroyWebview
    } else {
        HiddenWindowAction::Hide
    }
}


pub(crate) fn present_main_window<R: tauri::Runtime>(
    app: &AppHandle<R>,
    window: WebviewWindow<R>,
) -> bool {
    if window.show().is_err() {
        return false;
    }
    let _ = window.unminimize();
    let _ = window.set_focus();
    #[cfg(target_os = "macos")]
    {
        let _ = app.run_on_main_thread(activate_macos_application);
    }
    // Wake an existing shell or the newly created shell so it can restore the
    // Harness web UI after the window is shown again.
    let _ = app.emit("window-shown", ());
    // The user is back — clear the attention badge.
    let state = app.state::<HarnessState>();
    clear_badge(app, state.inner());
    state
        .keep_alive_after_window_destroy
        .store(false, Ordering::Release);
    true
}


pub(crate) fn show_main_window<R: tauri::Runtime>(app: &AppHandle<R>) {
    #[cfg(target_os = "macos")]
    {
        let _ = app.show();
    }

    if let Some(window) = app.get_webview_window("main") {
        if present_main_window(app, window) {
            return;
        }
    }

    let state = app.state::<HarnessState>().inner().clone();
    if state.main_window_recreating.swap(true, Ordering::AcqRel) {
        return;
    }

    // A destroyed main window keeps the app alive in the tray, but that flag
    // must not also block the replacement window from being created. The
    // destroy callback has already completed by the time a tray/Dock reopen
    // event reaches this path; if creation briefly races the native teardown,
    // the retry loop below handles it.
    state
        .keep_alive_after_window_destroy
        .store(false, Ordering::Release);

    // Tauri warns that creating a WebviewWindow synchronously from a window
    // or tray callback can deadlock on Windows. Rebuild off the event handler,
    // but dispatch the actual creation back to the Tauri main thread so the
    // macOS WKWebViewConfiguration can be created on its required thread.
    let app = app.clone();
    std::thread::spawn(move || {
        for _ in 0..40 {
            let (sender, receiver) = std::sync::mpsc::sync_channel(1);
            let app_for_main = app.clone();
            if app
                .run_on_main_thread(move || {
                    let window = match app_for_main.get_webview_window("main") {
                        Some(window) => Some(window),
                        None => match create_main_window(&app_for_main) {
                            Ok(window) => Some(window),
                            Err(error) => {
                                eprintln!("重建主窗口失败：{error}");
                                None
                            }
                        },
                    };
                    let shown = window
                        .map(|window| present_main_window(&app_for_main, window))
                        .unwrap_or(false);
                    let _ = sender.send(shown);
                })
                .is_err()
            {
                break;
            }
            if receiver
                .recv_timeout(Duration::from_millis(250))
                .unwrap_or(false)
            {
                state.main_window_recreating.store(false, Ordering::Release);
                return;
            }
            std::thread::sleep(Duration::from_millis(25));
        }
        state.main_window_recreating.store(false, Ordering::Release);
        eprintln!("重建主窗口超时");
    });
}

