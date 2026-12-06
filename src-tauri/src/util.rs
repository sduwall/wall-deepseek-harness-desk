#![allow(unused_imports)] // 兄弟模块 glob 导入属有意设计，未用到的不产生告警
use crate::prelude::*;

use crate::config::*;
use crate::models::*;
use crate::net::*;
use crate::version::*;
use crate::dsh::*;
use crate::runtime::*;
use crate::update::*;
use crate::window::*;
use crate::platform::*;
use crate::tray::*;

pub(crate) fn home_directory() -> Option<PathBuf> {
    // Windows 上优先使用原生用户目录（USERPROFILE / HOMEDRIVE+HOMEPATH），
    // 避免 MSYS/Git Bash / 某些启动器注入的 HOME 指向沙箱或临时目录，
    // 导致 dsh 的 profile 路径与系统 PATH 里的 dsh 不一致。
    #[cfg(windows)]
    {
        if let Some(home) = env::var_os("USERPROFILE") {
            return Some(PathBuf::from(home));
        }
        if let (Some(drive), Some(path)) = (env::var_os("HOMEDRIVE"), env::var_os("HOMEPATH")) {
            return Some(PathBuf::from(drive).join(path));
        }
    }

    if let Some(home) = env::var_os("HOME") {
        return Some(PathBuf::from(home));
    }

    None
}


pub(crate) fn is_executable(path: &Path) -> bool {
    if !path.is_file() {
        return false;
    }

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        return path
            .metadata()
            .map(|metadata| metadata.permissions().mode() & 0o111 != 0)
            .unwrap_or(false);
    }

    #[cfg(not(unix))]
    {
        // On Windows, only files with executable extensions can be launched
        // directly. npm generates a shebang script without extension (e.g.
        // `dsh`) alongside `dsh.cmd`; selecting the shebang script and passing
        // it to `Command::new` fails with os error 193. Restrict to real
        // executable extensions so `.cmd` is picked up and routed through
        // `cmd.exe /C` in `spawn_dsh`.
        const EXECUTABLE_EXTENSIONS: &[&str] = &["exe", "cmd", "bat", "com"];
        path.extension()
            .and_then(|extension| extension.to_str())
            .map(|extension| {
                EXECUTABLE_EXTENSIONS.contains(&extension.to_ascii_lowercase().as_str())
            })
            .unwrap_or(false)
    }
}


pub(crate) fn push_unique(paths: &mut Vec<PathBuf>, path: PathBuf) {
    if !paths.iter().any(|existing| existing == &path) {
        paths.push(path);
    }
}

/// 所有子进程的统一入口，替代 `Command::new`。
///
/// 本应用是 Windows 上的 GUI 进程（没有控制台）。这种进程去拉起任何控制台程序
/// ——`powershell`/`tasklist`/`taskkill`/`node`/`dsh`——系统都会给子进程**新分配
/// 一个可见的黑框控制台窗口**，命令一结束窗口就消失。于是"客户端启动时闪一下黑框"
/// 几乎全部来自启动链路上的探测命令（进程枚举、版本探测、harness 保活检查）。
///
/// `CREATE_NO_WINDOW` 让子进程照常运行但不建控制台窗口。放在创建处而不是每个
/// `spawn`/`output` 前手动加，是为了避免新写的调用点漏掉——漏一个就闪一次黑框。
pub(crate) fn hidden_command(program: impl AsRef<std::ffi::OsStr>) -> Command {
    #[allow(unused_mut)]
    let mut command = hidden_command(program);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        command.creation_flags(CREATE_NO_WINDOW);
    }
    command
}


#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
/// Quote a path for a POSIX shell single-quoted string.
pub(crate) fn shell_single_quote(value: &str) -> String {
    format!("'{}'", value.replace('\'', "'\\''"))
}


pub(crate) fn process_path(program: &Path, app: &AppHandle) -> String {
    let mut paths = Vec::new();
    if let Some(parent) = program.parent() {
        paths.push(parent.to_path_buf());
    }
    paths.extend(managed_node_bin_directories(Some(app)));
    if let Some(path) = env::var_os("PATH") {
        let system_paths: Vec<PathBuf> = env::split_paths(&path).collect();
        paths.extend(system_paths);
    }
    if let Some(home) = home_directory() {
        paths.extend([
            home.join(".local/bin"),
            home.join(".volta/bin"),
            home.join("Library/pnpm"),
        ]);
    }
    #[cfg(unix)]
    paths.extend([
        PathBuf::from("/opt/homebrew/bin"),
        PathBuf::from("/usr/local/bin"),
        PathBuf::from("/usr/bin"),
        PathBuf::from("/bin"),
    ]);

    let mut seen = HashSet::new();
    paths.retain(|path| seen.insert(path.to_string_lossy().into_owned()));
    env::join_paths(paths)
        .map(|value| value.to_string_lossy().into_owned())
        .unwrap_or_default()
}


pub(crate) fn shell_literal(path: &Path) -> String {
    path.to_string_lossy().replace('\'', "''")
}


/// 前端可调用的日志桥：把 WebView 里的诊断信息追加到 wall_harness_debug.log。
/// catalogSync 等前端逻辑此前用 console.debug，不会进这个文件；统一走这里便于排查
/// 实时订阅为什么没建立（拿凭证 / 连 WS / 订阅生效 / 收到事件 / 重连）。
#[tauri::command]
pub(crate) fn log_debug_message(message: String) {
    let _ = log_debug(message);
}

pub(crate) fn log_debug(message: String) -> std::io::Result<()> {
    use std::fs::OpenOptions;
    use std::io::Write;

    let log_path = std::env::current_exe()
        .ok()
        .and_then(|exe| exe.parent().map(|p| p.to_path_buf()))
        .unwrap_or_else(|| std::path::PathBuf::from("."))
        .join("wall_harness_debug.log");

    let mut file = OpenOptions::new().create(true).append(true).open(log_path)?;
    let line = format!(
        "[{}] {}\n",
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or(0),
        message
    );
    file.write_all(line.as_bytes())
}


pub(crate) fn safe_asset_filename(name: &str) -> String {
    Path::new(name)
        .file_name()
        .and_then(|name| name.to_str())
        .filter(|name| !name.is_empty())
        .unwrap_or("DeepSeekHarnessDesk-update")
        .to_string()
}


#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
pub(crate) fn current_app_bundle() -> Option<PathBuf> {
    let executable = env::current_exe().ok()?;
    executable
        .ancestors()
        .find(|path| path.extension().is_some_and(|extension| extension == "app"))
        .map(Path::to_path_buf)
}


#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
pub(crate) fn find_app_bundle(root: &Path) -> Option<PathBuf> {
    if root.extension().is_some_and(|extension| extension == "app") {
        return Some(root.to_path_buf());
    }
    let entries = fs::read_dir(root).ok()?;
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            if let Some(app) = find_app_bundle(&path) {
                return Some(app);
            }
        }
    }
    None
}


#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
pub(crate) fn shell_quote(value: &Path) -> String {
    format!("'{}'", value.to_string_lossy().replace('\'', "'\\''"))
}


#[cfg(target_os = "macos")]
pub(crate) fn macos_app_version(app: &Path) -> Option<String> {
    let info = app.join("Contents/Info.plist");
    let output = hidden_command("/usr/bin/plutil")
        .args(["-extract", "CFBundleShortVersionString", "raw", "-o", "-"])
        .arg(info)
        .output()
        .ok()?;
    if !output.status.success() {
        return None;
    }
    Some(String::from_utf8_lossy(&output.stdout).trim().to_string())
}


#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
pub(crate) fn xml_escape(value: &str) -> String {
    value
        .replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&apos;")
}

