#![allow(unused_imports)] // 兄弟模块 glob 导入属有意设计，未用到的不产生告警
use crate::prelude::*;

use crate::config::*;
use crate::models::*;
use crate::net::*;
use crate::version::*;
use crate::util::*;
use crate::runtime::*;
use crate::update::*;
use crate::window::*;
use crate::platform::*;
use crate::tray::*;
use tauri_plugin_opener::OpenerExt;

#[derive(Clone, Debug)]
pub(crate) struct DshCommand {
    pub(crate) program: PathBuf,
}


pub(crate) fn is_port_available(port: u16) -> bool {
    // dsh 默认端口场景 webserver 监听 0.0.0.0，改用其他端口时经 cordis patch
    // 监听 127.0.0.1。macOS/BSD 下 SO_REUSEADDR 会让部分地址组合允许二次绑定，
    // 单一地址探测可能误判，因此 0.0.0.0 与 127.0.0.1 都必须可绑定才视为可用，
    // 覆盖两种监听方式及常见的 SO_REUSEADDR 占位场景。
    std::net::TcpListener::bind(("0.0.0.0", port)).is_ok()
        && std::net::TcpListener::bind(("127.0.0.1", port)).is_ok()
}

/// dsh 的 `--port` 参数在 `--profile web` 模式下不控制 webserver 端口
/// （实测 0.1.1-rc.2 固定绑定 3080）。webserver 端口只能通过 cordis patch
/// 按 id 覆盖 `webserver` 行的 config 来指定。生成对应 patch 文件。
pub(crate) fn write_webserver_port_patch(app: &AppHandle, port: u16) -> Option<PathBuf> {
    let directory = app.path().app_data_dir().ok()?;
    fs::create_dir_all(&directory).ok()?;
    let path = directory.join("web-port.patch.yml");
    let contents = format!(
        "- id: webserver\n  config:\n    host: '127.0.0.1'\n    port: {port}\n"
    );
    fs::write(&path, contents).ok()?;
    Some(path)
}


/// 检测当前 dsh 是否支持 `--patch` 顶层选项（老版本可能没有，传了会被
/// 透传成未知参数导致 web app 解析失败退出）。启动一次约几百毫秒，仅在
/// 需要非默认端口时调用。
pub(crate) fn dsh_supports_patch_for_command(command: &DshCommand) -> bool {
    let mut probe = hidden_command(&command.program);
    probe.arg("--help");
    apply_no_window(&mut probe);
    probe
        .output()
        .ok()
        .map(|output| String::from_utf8_lossy(&output.stdout).contains("--patch"))
        .unwrap_or(false)
}


pub(crate) fn managed_dsh_version_paths(app: Option<&AppHandle>) -> Vec<(String, PathBuf)> {
    let mut versions = Vec::new();
    for runtime_root in runtime_roots(app) {
        let runtime_dsh = runtime_root.join("dsh");
        let Ok(entries) = fs::read_dir(runtime_dsh) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if !path.is_dir() {
                continue;
            }
            if let Some(version) = entry.file_name().to_str() {
                versions.push((version.to_string(), path));
            }
        }
    }
    versions.sort_by(|(left_version, _), (right_version, _)| {
        compare_versions(right_version, left_version)
    });
    versions
}


pub(crate) fn managed_dsh_version(app: Option<&AppHandle>) -> Option<String> {
    let executable = dsh_executable;
    managed_dsh_version_paths(app)
        .into_iter()
        .find(|(_, path)| is_executable(&executable(path)))
        .map(|(version, _)| version)
}


pub(crate) fn managed_node_root(app: Option<&AppHandle>) -> Option<PathBuf> {
    let mut versions = Vec::new();
    for runtime_root in runtime_roots(app) {
        let runtime_node = runtime_root.join("node");
        let Ok(entries) = fs::read_dir(runtime_node) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_dir() {
                if let Some(version) = entry.file_name().to_str() {
                    versions.push((version.to_string(), path));
                }
            }
        }
    }
    versions.sort_by(|(left_version, _), (right_version, _)| {
        compare_versions(right_version, left_version)
    });
    versions
        .into_iter()
        .find(|(_, path)| is_executable(&node_executable(path)))
        .map(|(_, path)| path)
}


/// Expose the managed `dsh` CLI to the user's shell.
///
/// The dsh launcher script starts with `#!/usr/bin/env node`, so running it
/// directly from a terminal requires a system Node.js that may be missing or
/// a different version than the one the App manages. This writes a small
/// wrapper into `~/.local/bin/dsh` (which is on the default PATH for most
/// Unix shells) that invokes the bundled runtime Node against the newest
/// managed dsh package, so `dsh` works in the terminal without extra setup.
///
/// No-op when the dsh in use comes from `DSH_BIN` or the system PATH (it is
/// already reachable), or on Windows.
pub(crate) fn link_dsh_to_path(app: &AppHandle) {
    #[cfg(unix)]
    {
        // Only create the wrapper when the active dsh is one we manage; a
        // user-provided dsh (DSH_BIN / system PATH) is already reachable.
        let Some((_, dsh_root)) = managed_dsh_version_paths(Some(app))
            .into_iter()
            .find(|(_, path)| is_executable(&dsh_executable(path)))
        else {
            return;
        };
        let Some(node_root) = managed_node_root(Some(app)) else {
            return;
        };
        let node = node_executable(&node_root);
        let script = dsh_executable(&dsh_root);

        let Some(home) = home_directory() else {
            return;
        };
        let bin_dir = home.join(".local/bin");
        if !bin_dir.is_dir() && fs::create_dir_all(&bin_dir).is_err() {
            return;
        }

        let wrapper = format!(
            "#!/bin/sh\nexec {} {} \"$@\"\n",
            shell_single_quote(&node.to_string_lossy()),
            shell_single_quote(&script.to_string_lossy()),
        );
        let target = bin_dir.join("dsh");
        let temp = bin_dir.join(".dsh-wrapper.tmp");
        if fs::write(&temp, wrapper).is_err() {
            return;
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = fs::set_permissions(&temp, fs::Permissions::from_mode(0o755));
        }
        let _ = fs::rename(&temp, &target);
    }
    #[cfg(not(unix))]
    {
        let _ = app;
    }
}


pub fn dsh_candidates(app: Option<&AppHandle>) -> Vec<PathBuf> {
    let mut candidates = Vec::new();

    if let Some(value) = env::var_os("DSH_BIN") {
        let explicit = PathBuf::from(value);
        if explicit.is_absolute()
            || explicit
                .parent()
                .is_some_and(|parent| !parent.as_os_str().is_empty())
        {
            push_unique(&mut candidates, explicit);
        }
    }

    #[cfg(windows)]
    let names = ["dsh", "dsh.exe", "dsh.cmd", "dsh.bat"]
        .into_iter()
        .map(String::from)
        .collect::<Vec<_>>();
    #[cfg(not(windows))]
    let names = vec!["dsh".to_string()];

    // Reuse both the runtime created by the old Swift client and the Tauri
    // app-data runtime created by the first-run installer. Always prefer the
    // newest managed package so an installed dsh update becomes active.
    for (_, version_dir) in managed_dsh_version_paths(app) {
        for name in &names {
            push_unique(
                &mut candidates,
                version_dir.join("node_modules/.bin").join(name),
            );
        }
    }

    let mut search_directories = Vec::new();
    if let Some(path) = env::var_os("PATH") {
        search_directories.extend(env::split_paths(&path));
    }

    if let Some(home) = home_directory() {
        search_directories.extend([
            home.join(".local/bin"),
            home.join("bin"),
            home.join(".npm-global/bin"),
            home.join(".volta/bin"),
            home.join("Library/pnpm"),
        ]);

        #[cfg(windows)]
        {
            if let Some(app_data) = env::var_os("APPDATA") {
                search_directories.push(PathBuf::from(app_data).join("npm"));
            }
        }
    }

    #[cfg(unix)]
    search_directories.extend([
        PathBuf::from("/opt/homebrew/bin"),
        PathBuf::from("/usr/local/bin"),
        PathBuf::from("/usr/bin"),
        PathBuf::from("/bin"),
    ]);

    for directory in search_directories {
        for name in &names {
            push_unique(&mut candidates, directory.join(name));
        }
    }

    candidates
}


pub(crate) fn dsh_command(app: &AppHandle) -> Option<DshCommand> {
    // 三种来源模式：
    // - bundled：只用应用托管的那份。没装就返回 None，让上层提示安装，
    //   绝不静默回退到系统 dsh（回退会违背用户选择，且界面会显示错误的来源）；
    // - system：只用系统环境里的 dsh（DSH_BIN → PATH），忽略内置那份；
    // - auto：内置优先，没有才回退（历史行为）。
    let candidates = match runtime_mode(app) {
        RuntimeMode::Bundled => managed_dsh_version_paths(Some(app))
            .into_iter()
            .flat_map(|(_, version_dir)| {
                managed_dsh_names()
                    .into_iter()
                    .map(move |name| version_dir.join("node_modules/.bin").join(name))
            })
            .collect::<Vec<_>>(),
        RuntimeMode::System => dsh_candidates(Some(app))
            .into_iter()
            .filter(|candidate| !is_managed_candidate(app, candidate))
            .collect::<Vec<_>>(),
        RuntimeMode::Auto => dsh_candidates(Some(app)),
    };

    candidates
        .into_iter()
        .find(|candidate| is_executable(candidate))
        .map(|program| DshCommand { program })
}


/// 该候选是否落在应用托管的 runtime 目录内（用于「只用系统 dsh」时剔除内置）。
fn is_managed_candidate(app: &AppHandle, candidate: &Path) -> bool {
    let normalized = normalize_path(candidate);
    managed_dsh_version_paths(Some(app))
        .into_iter()
        .any(|(_, version_dir)| normalized.starts_with(normalize_path(&version_dir)))
}


/// 托管的 dsh 候选文件名（与 dsh_candidates 的系统命名保持一致）。
#[cfg(windows)]
fn managed_dsh_names() -> Vec<&'static str> {
    vec!["dsh", "dsh.exe", "dsh.cmd", "dsh.bat"]
}

#[cfg(not(windows))]
fn managed_dsh_names() -> Vec<&'static str> {
    vec!["dsh"]
}


/// 判定当前生效 dsh 的来源，用于启动页如实显示「内置 / 系统 / 自定义」。
///
/// 优先级与 `dsh_candidates` 一致：先看是否 DSH_BIN 显式指定，再看是否落在
/// 应用托管的 runtime 目录内，其余视为系统 PATH。路径统一做规范化比较，
/// 避免 Windows 盘符大小写、`./` 等差异导致误判成系统 dsh。
pub(crate) fn dsh_source(app: &AppHandle, command: Option<&DshCommand>) -> RuntimeSource {
    let Some(command) = command else {
        return RuntimeSource::System;
    };
    let program = normalize_path(&command.program);

    if let Some(value) = env::var_os("DSH_BIN") {
        let explicit = normalize_path(&PathBuf::from(value));
        if !explicit.as_os_str().is_empty() && program == explicit {
            return RuntimeSource::Custom;
        }
    }

    for (_, version_dir) in managed_dsh_version_paths(Some(app)) {
        let managed = normalize_path(&dsh_executable(&version_dir));
        if program == managed || program.starts_with(&normalize_path(&version_dir)) {
            return RuntimeSource::Bundled;
        }
    }

    RuntimeSource::System
}


/// 规范化路径用于比较：转为绝对路径并统一大小写（Windows 盘符不敏感）。
fn normalize_path(path: &Path) -> PathBuf {
    let absolute = if path.is_absolute() {
        path.to_path_buf()
    } else {
        env::current_dir()
            .unwrap_or_else(|_| PathBuf::from("."))
            .join(path)
    };
    #[cfg(windows)]
    {
        let text = absolute.to_string_lossy().to_lowercase();
        PathBuf::from(text)
    }
    #[cfg(not(windows))]
    {
        absolute
    }
}

// `--no-open` was added to the web profile after the first bundled dsh
// release. Older versions never opened a browser, so omit the flag for them
// instead of making the Harness fail on an unknown option.

pub fn dsh_supports_no_open(version: &str) -> bool {
    compare_versions(version, "0.1.0-rc.8") != VersionOrdering::Less
}


pub(crate) fn dsh_supports_no_open_for_command(command: &DshCommand, app: &AppHandle) -> bool {
    // For managed dsh the installed version is known; compare against the
    // first release that ships `--no-open`.
    if let Some((version, _)) = managed_dsh_version_paths(Some(app))
        .into_iter()
        .find(|(_, path)| dsh_executable(path) == command.program)
    {
        return dsh_supports_no_open(&version);
    }
    // For a user-provided dsh (DSH_BIN / system PATH) probe its version so
    // we still pass `--no-open` on a modern binary. Without this, dsh opens
    // a browser at startup and the client iframe ends up competing with it
    // for the same backend — both UIs keep their own localStorage / session,
    // so messages entered in the client appear in the browser instead.
    // Default to false only when the probe fails, to preserve the existing
    // safety net for ancient dsh builds that crash on unknown options.
    dsh_probe_version(&command.program)
        .map(|version| dsh_supports_no_open(&version))
        .unwrap_or(false)
}


/// Read the version of a non-managed `dsh` binary by running `dsh --version`
/// once and parsing the trailing token. Returns `None` on any failure (bad
/// exit, unparsable output) so the caller can keep the safe default.
pub(crate) fn dsh_probe_version(program: &Path) -> Option<String> {
    let mut probe = hidden_command(program);
    probe.arg("--version");
    apply_no_window(&mut probe);
    let output = probe.output().ok()?;
    if !output.status.success() {
        return None;
    }
    let stdout = String::from_utf8_lossy(&output.stdout);
    let candidate = stdout.split_whitespace().last()?;
    let stripped = candidate.trim_start_matches(['v', 'V']);
    if !is_safe_package_version(stripped) {
        return None;
    }
    Some(stripped.to_string())
}


pub fn is_managed_harness_command(
    command: &str,
    executable_path: &Path,
    port_start: u16,
    port_end: u16,
) -> bool {
    // Recognize both dsh forms across versions and arbitrary profile names
    // (built-in `web`, custom `wall`, etc.). The profile token may be
    // positional (`<name>`) or explicit (`--profile <name>`); an optional
    // `--patch <path>` overlay may precede it. The port must be the first
    // `--port` argument and lie in the managed range; nothing but an optional
    // `--no-open` may follow.
    let executable = executable_path.to_string_lossy();
    let Some(port_idx) = command.find("--port ") else {
        return false;
    };
    // The program must appear as a standalone token so a path like `/tmp/dsh`
    // does not falsely match `.../node_modules/.bin/dsh`.
    let Some(exe_idx) = command.rfind(&executable.to_string()) else {
        return false;
    };
    if exe_idx > 0
        && !command[..exe_idx]
            .chars()
            .last()
            .is_some_and(|character| character.is_whitespace())
    {
        return false;
    }
    let between = command[exe_idx + executable.len()..port_idx].trim();
    // `between` must be a profile spec. Reject a bare `dsh --port` (no profile
    // at all); accept a positional name (`web`) or an explicit `--profile`.
    let profile_specified = !between.is_empty()
        && (between.contains("--profile") || !between.starts_with('-'));
    if !profile_specified {
        return false;
    }
    let arguments = &command[port_idx + "--port ".len()..];
    let Some(port_text) = arguments.split_whitespace().next() else {
        return false;
    };
    let Ok(port) = port_text.parse::<u16>() else {
        return false;
    };
    let trailing_arguments = arguments[port_text.len()..].trim();
    (port_start..=port_end).contains(&port)
        && matches!(trailing_arguments, "" | "--no-open")
}


// Cross-platform process enumeration: returns (pid, parent_pid, command_line)
// for every visible process. On Windows the legacy /bin/ps path used to fail
// silently, which caused existing_dsh_web_process_ids to return an empty list
// and let stale dsh instances keep holding the task-board ledger lock.
#[cfg(target_os = "windows")]
fn list_processes() -> Vec<(u32, u32, String)> {
    let script = "Get-CimInstance Win32_Process -ErrorAction SilentlyContinue | ForEach-Object { $c = if ($_.CommandLine) { $_.CommandLine } else { '' }; \"$($_.ProcessId)|$($_.ParentProcessId)|$c\" }";
    let Ok(out) = hidden_command("powershell")
        .args(["-NoProfile", "-NonInteractive", "-Command", script])
        .output()
    else {
        return Vec::new();
    };
    String::from_utf8_lossy(&out.stdout)
        .lines()
        .filter_map(|line| {
            let mut it = line.splitn(3, '|');
            let pid = it.next()?.trim().parse::<u32>().ok()?;
            let ppid = it.next()?.trim().parse::<u32>().ok()?;
            let cmd = it.next().unwrap_or("").to_string();
            Some((pid, ppid, cmd))
        })
        .collect()
}

#[cfg(not(target_os = "windows"))]
fn list_processes() -> Vec<(u32, u32, String)> {
    let Ok(out) = hidden_command("/bin/ps")
        .args(["-axo", "pid=,ppid=,command="])
        .output()
    else {
        return Vec::new();
    };
    String::from_utf8_lossy(&out.stdout)
        .lines()
        .filter_map(|line| {
            let fields = line.trim_start();
            let pid_text = fields.split_whitespace().next()?;
            let after_pid = fields.strip_prefix(pid_text)?.trim_start();
            let ppid_text = after_pid.split_whitespace().next()?;
            let cmd = after_pid.strip_prefix(ppid_text)?.trim_start().to_string();
            let pid = pid_text.parse::<u32>().ok()?;
            let ppid = ppid_text.parse::<u32>().ok()?;
            Some((pid, ppid, cmd))
        })
        .collect()
}


pub(crate) fn existing_dsh_web_process_ids(app: &AppHandle) -> Vec<u32> {
    // Any dsh the user might have launched locally — managed installs,
    // `~/.local/bin/dsh` wrapper, DSH_BIN, or PATH-resolved dsh — counts as
    // a candidate. The command-line matcher below keys off the executable
    // path, so including every candidate keeps the cleanup logic portable
    // across terminal launches, `dsh web` from a shell, and stale managed
    // processes.
    let mut executable_paths: Vec<PathBuf> = dsh_candidates(Some(app))
        .into_iter()
        .filter(|candidate| is_executable(candidate))
        .collect();
    for (_, version_dir) in managed_dsh_version_paths(Some(app)) {
        push_unique(&mut executable_paths, dsh_executable(&version_dir));
    }
    if executable_paths.is_empty() {
        return Vec::new();
    }

    // Don't reap the App itself, the Harness child we already manage, or
    // anything we (the App) are the direct parent of — spawn_dsh uses
    // process_group(0), so the dsh child's ppid equals std::process::id().
    let current_pid = std::process::id();
    let exclude: HashSet<u32> = std::iter::once(current_pid)
        .chain(tracked_child_pid(app))
        .collect();

    list_processes()
        .into_iter()
        .filter_map(|(pid, parent_pid, command)| {
            if exclude.contains(&pid) || exclude.contains(&parent_pid) {
                return None;
            }
            executable_paths
                .iter()
                .any(|path| is_managed_harness_command(&command, path, PORT_START, PORT_END))
                .then_some(pid)
        })
        .collect()
}


pub(crate) fn tracked_child_pid(app: &AppHandle) -> Option<u32> {
    let state = app.state::<HarnessState>();
    state
        .child
        .lock()
        .ok()
        .and_then(|guard| guard.as_ref().map(|child| child.id()))
}


// Walk the process tree rooted at `root_pid` and return every descendant pid.
// Only used by the Unix terminate implementation; on Windows `taskkill /T`
// handles subtree termination natively.
#[cfg(not(target_os = "windows"))]
pub(crate) fn descendant_pids(root_pid: u32) -> Vec<u32> {
    let mut children: HashMap<u32, Vec<u32>> = HashMap::new();
    for (pid, ppid) in list_processes().into_iter().map(|(p, pp, _)| (p, pp)) {
        children.entry(ppid).or_default().push(pid);
    }
    let mut result = Vec::new();
    let mut frontier = vec![root_pid];
    while let Some(pid) = frontier.pop() {
        if let Some(kids) = children.get(&pid) {
            for child in kids {
                result.push(*child);
                frontier.push(*child);
            }
        }
    }
    result
}


#[cfg(target_os = "windows")]
#[allow(dead_code)] // only consumed by the Unix terminate implementation
pub(crate) fn process_is_alive(pid: u32) -> bool {
    // tasklist CSV format includes the quoted PID: ...,"<pid>",...
    hidden_command("tasklist")
        .args(["/FI", &format!("PID eq {pid}"), "/NH", "/FO", "CSV"])
        .output()
        .map(|out| {
            String::from_utf8_lossy(&out.stdout)
                .lines()
                .any(|line| line.contains(&format!(",\"{pid}\",")))
        })
        .unwrap_or(false)
}

#[cfg(not(target_os = "windows"))]
pub(crate) fn process_is_alive(pid: u32) -> bool {
    hidden_command("/bin/kill")
        .args(["-0", &pid.to_string()])
        .status()
        .map(|status| status.success())
        .unwrap_or(false)
}


// Windows has no graceful TERM signal; taskkill /T /F atomically tears down
// the target process and all of its descendants in a single call.
#[cfg(target_os = "windows")]
pub(crate) fn terminate_dsh_web_process(pid: u32) {
    let _ = hidden_command("taskkill")
        .args(["/F", "/T", "/PID", &pid.to_string()])
        .status();
}

#[cfg(not(target_os = "windows"))]
pub(crate) fn terminate_dsh_web_process(pid: u32) {
    // Walk the process tree instead of signalling the whole process group:
    // user-launched dsh web servers share their parent shell's pgrp, and
    // TERM to a negative pid would tear down the terminal session. Descendants
    // fetched via ps only target the dsh subtree (and its node workers).
    let descendants = descendant_pids(pid);
    for descendant in &descendants {
        let _ = hidden_command("/bin/kill")
            .args(["-TERM", &descendant.to_string()])
            .status();
    }
    let _ = hidden_command("/bin/kill")
        .args(["-TERM", &pid.to_string()])
        .status();

    let deadline = Instant::now() + Duration::from_secs(2);
    while process_is_alive(pid) && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(100));
    }
    if process_is_alive(pid) {
        for descendant in &descendants {
            let _ = hidden_command("/bin/kill")
                .args(["-KILL", &descendant.to_string()])
                .status();
        }
        let _ = hidden_command("/bin/kill")
            .args(["-KILL", &pid.to_string()])
            .status();
    }
}


pub(crate) fn reap_existing_dsh_web_processes(app: &AppHandle) -> Vec<u32> {
    let process_ids = existing_dsh_web_process_ids(app);
    for pid in &process_ids {
        terminate_dsh_web_process(*pid);
    }
    process_ids
}


pub fn dsh_web_arguments(
    profile: &str,
    port: u16,
    no_open_supported: bool,
    port_patch: Option<&Path>,
) -> Vec<String> {
    dsh_web_arguments_with_patches(profile, port, no_open_supported, port_patch, &[])
}

/// 启动参数构造，可携带多个 patch 覆盖层。
///
/// `--patch` 是 dsh 顶层选项（用于覆盖 webserver 端口、工作台隔离规则等），必须出现在
/// --profile 之前，属于顶层参数；--profile <name> 指定要启动的 profile；其后的 --port /
/// --no-open 则透传给 web app 作为应用参数。三种组合都经实测可正常启动：
///   dsh --patch <p> --profile <name> --port <port> --no-open
///
/// dsh 的 patch 层按「bundles → profile → home → 命令行 overlays」顺序叠加，
/// 多个 `--patch` 会依次应用，后者覆盖前者，因此端口 patch 与工作台 patch
/// 可以各传一份互不干扰。
pub fn dsh_web_arguments_with_patches(
    profile: &str,
    port: u16,
    no_open_supported: bool,
    port_patch: Option<&Path>,
    extra_patches: &[PathBuf],
) -> Vec<String> {
    let mut arguments = Vec::new();
    if let Some(patch) = port_patch {
        arguments.push("--patch".to_string());
        arguments.push(patch.to_string_lossy().into_owned());
    }
    for patch in extra_patches {
        arguments.push("--patch".to_string());
        arguments.push(patch.to_string_lossy().into_owned());
    }
    arguments.push("--profile".to_string());
    arguments.push(profile.to_string());
    // --port / --no-open 对所有 profile 都尝试传入：web 型 profile（内置 web、
    // wall、wall-web 等）会接受并以内嵌端口启动；CLI 型 profile（如 wall-acp /
    // tui）若其 app 不认这些选项会在 stderr 打印 `unknown option` 并退出——这种情况
    // 由 start_harness_inner 在 stderr 中探测到后判定为 CLI 型并优雅停止，而不是
    // 靠 profile 名字预判（名字启发式曾把 `wall` 误判成非 web）。
    arguments.extend(["--port".to_string(), port.to_string()]);
    if no_open_supported {
        arguments.push("--no-open".to_string());
    }
    arguments
}


/// 启动 dsh 子进程，可附加额外的 patch 覆盖层（如工作台隔离层）。
///
/// dsh 的 patch 层按「bundles → profile → home → 命令行 overlays」顺序叠加，
/// 多个 `--patch` 依次应用，后者覆盖前者；因此端口 patch 与工作台 patch
/// 各传一份互不干扰。
pub(crate) fn spawn_dsh_with_patches(
    command: &DshCommand,
    profile: &str,
    port: u16,
    port_patch: Option<&Path>,
    extra_patches: &[PathBuf],
    app: &AppHandle,
    workspace_code: &str,
    client_id: &str,
) -> std::io::Result<Child> {
    let is_windows_script = cfg!(windows)
        && command
            .program
            .extension()
            .and_then(|extension| extension.to_str())
            .is_some_and(|extension| {
                matches!(extension.to_ascii_lowercase().as_str(), "cmd" | "bat")
            });

    let mut process = if is_windows_script {
        let dsh_root = command.program.parent().unwrap();
        let bin_js = dsh_root.join("node_modules").join("@deepseek-ai").join("dsh").join("lib").join("bin.js");
        let node_exe = dsh_root.join("node.exe");
        let managed_node = managed_node_bin_directories(Some(app)).first().map(|dir| dir.join("node.exe"));
        let node = if node_exe.exists() { node_exe } else { managed_node.unwrap_or_else(|| PathBuf::from("node")) };
        let mut process = hidden_command(&node);
        process.arg(&bin_js);
        process
    } else {
        hidden_command(&command.program)
    };

    // Cap the Harness backend's V8 heap so a long-lived session cannot balloon
    // to multiple GB of memory. 1 GB is ~5x the current steady-state usage.
    let node_options = env::var("NODE_OPTIONS")
        .map(|existing| format!("{existing} --max-old-space-size=1024"))
        .unwrap_or_else(|_| "--max-old-space-size=1024".to_string());

    let no_open_supported = dsh_supports_no_open_for_command(command, app);
    let arguments = dsh_web_arguments_with_patches(
        profile,
        port,
        no_open_supported,
        port_patch,
        extra_patches,
    );
    // Langfuse 可观测：注入多租户上下文与用户配置。插件读取这些环境变量，
    // 桌面壳不做埋点。密钥只进 dsh 子进程环境，不写 patch、不进日志。
    let langfuse_vars = crate::langfuse::langfuse_env_vars(app, profile, workspace_code, client_id);

    process
        .args(&arguments)
        .current_dir(home_directory().unwrap_or_else(|| PathBuf::from(".")))
        .env("PATH", process_path(&command.program, app))
        .env("NODE_OPTIONS", node_options)
        .envs(langfuse_vars)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());

    apply_no_window(&mut process);

    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        // Put dsh and the Node process it launches in their own group so a
        // stop/restart cannot leave an orphaned Harness server behind.
        process.process_group(0);
    }

    process.spawn()
}


pub(crate) fn open_external_url(url: &str) -> Result<(), String> {
    if !url.starts_with("https://") {
        return Err("只允许打开 HTTPS 更新地址。".to_string());
    }
    #[cfg(target_os = "macos")]
    let result = hidden_command("open").arg(url).status();
    #[cfg(target_os = "windows")]
    let result = {
        let mut open_cmd = hidden_command("cmd");
        open_cmd.args(["/C", "start", "", url]);
        apply_no_window(&mut open_cmd);
        open_cmd.status()
    };
    #[cfg(target_os = "linux")]
    let result = hidden_command("xdg-open").arg(url).status();
    result
        .map_err(|error| format!("打开链接失败：{error}"))?
        .success()
        .then_some(())
        .ok_or_else(|| "打开链接失败。".to_string())
}



pub(crate) fn remember_log(logs: &Arc<Mutex<VecDeque<HarnessLog>>>, log: HarnessLog) {
    if let Ok(mut logs) = logs.lock() {
        logs.push_back(log);
        while logs.len() > MAX_LOG_LINES {
            logs.pop_front();
        }
    }
}


pub(crate) fn emit_log(
    app: &AppHandle,
    logs: &Arc<Mutex<VecDeque<HarnessLog>>>,
    stream: &str,
    message: impl Into<String>,
) {
    let log = HarnessLog {
        stream: stream.to_string(),
        message: message.into(),
    };
    if let Ok(directory) = app.path().app_data_dir() {
        let directory = directory.join("logs");
        if fs::create_dir_all(&directory).is_ok() {
            if let Ok(mut file) = OpenOptions::new()
                .create(true)
                .append(true)
                .open(directory.join("harness.log"))
            {
                let timestamp = SystemTime::now()
                    .duration_since(UNIX_EPOCH)
                    .map(|duration| duration.as_secs())
                    .unwrap_or_default();
                let _ = writeln!(file, "[{timestamp}] [{}] {}", log.stream, log.message);
            }
        }
    }
    remember_log(logs, log.clone());
    let _ = app.emit("harness-output", log);
}


/// 从 dsh stdout 的 `dsh web: <url>` 行提取 process launch token。
/// dsh >= 0.1.5 打印的 URL 形如：
/// `dsh web: http://127.0.0.1:3080/?token=Abc_-123 (LAN: http://10.0.0.5:3080/?token=...)`
/// 取循环地址那一个 token（第一个 token= 之后到 `&` / 空白 / `)` 为止）。
pub fn extract_announced_web_token(message: &str) -> Option<String> {
    let after_prefix = message.strip_prefix("dsh web:")?.trim_start();
    // 只解析该 URL 的查询串；URL 到空白结束。
    let url = after_prefix.split_whitespace().next()?;
    let query = url.split_once('?').map(|(_, q)| q).unwrap_or("");
    for pair in query.split('&') {
        if let Some(value) = pair.strip_prefix("token=") {
            if !value.is_empty() {
                return Some(value.to_string());
            }
        }
    }
    None
}

/// 从 `dsh web:` 行携带的 URL 中解析出 dsh 实际监听的端口。dsh 可能因 profile
/// 实现不同而忽略我们传入的 `--port`，改用自身默认端口（如内置 web 默认 3080），
/// 此时用这一真实端口做探活 / 内嵌，才能保证页面正确加载（否则会出现"端口不匹配
/// 探活超时"）。解析失败返回 None，调用方回退到传入端口。
fn parse_dsh_web_port(url: &str) -> Option<u16> {
    let authority = url
        .trim_start_matches("https://")
        .trim_start_matches("http://")
        .split('/')
        .next()?;
    let port = authority.rsplit_once(':')?.1;
    port.parse::<u16>().ok()
}

/// stdout 专用读取器：行为与 `spawn_output_reader` 一致，但额外从
/// `dsh web:` 行捕获 launch token 写入 `web_token`，并把首屏 URL 重写为
/// 带 token 的形式落到日志（便于排查）。token 只在首次出现时捕获一次。
///
/// `epoch` 为本次启动的代际号（由 `start_harness_inner` 在每次启动前递增）。
/// 被强杀进程遗留的读取线程属于旧代际，其管道可能在关闭前延迟 flush 出旧
/// `dsh web:` 行；这些旧线程会在写 `web_token` / `web_server_announced` /
/// 端口前校验当前代际，代际不符则跳过写入，避免污染新进程的就绪判定
/// （表现为自动重启后探活拿到旧 token 或 401、自愈卡死）。
pub(crate) fn spawn_stdout_token_reader<R>(
    reader: R,
    app: AppHandle,
    state: HarnessState,
    epoch: u64,
) where
    R: Read + Send + 'static,
{
    std::thread::spawn(move || {
        let mut reader = BufReader::new(reader);
        let mut line = Vec::new();
        loop {
            line.clear();
            match reader.read_until(b'\n', &mut line) {
                Ok(0) => break,
                Ok(_) => {
                    let message = String::from_utf8_lossy(&line)
                        .trim_end_matches(['\r', '\n'])
                        .to_string();
                    if message.is_empty() {
                        continue;
                    }
                    // `dsh web: <url>?token=...` 行：捕获 token 的同时，解析 dsh 实际
                    // 监听端口并写回 state.port，使探活 / 内嵌使用真实端口（部分 profile
                    // 会忽略我们传入的 --port，改用自身默认端口）。
                    if let Some(after) = message.strip_prefix("dsh web:") {
                        // 仅当本线程仍属于当前代际时才允许写入，杜绝被强杀进程
                        // 遗留的旧读取线程把旧 token / 旧端口写回新进程状态。
                        if state.harness_epoch.load(Ordering::Acquire) == epoch {
                            // 确认 dsh 确实以 Web 服务模式启动（提供可内嵌的 Web 界面）。
                            // 探活循环据此在宽限时间后判定"非 Web profile"并快速失败。
                            state
                                .web_server_announced
                                .store(true, Ordering::Relaxed);
                            let url = after.trim_start().split_whitespace().next().unwrap_or("");
                            if let Some(real_port) = parse_dsh_web_port(url) {
                                state.port.store(real_port, Ordering::Relaxed);
                            }
                            if let Some(token) = extract_announced_web_token(&message) {
                                if let Ok(mut guard) = state.web_token.lock() {
                                    if guard.is_none() {
                                        *guard = Some(token);
                                    }
                                }
                            }
                        }
                    }
                    emit_log(&app, &state.logs, "stdout", message);
                }
                Err(error) => {
                    emit_log(&app, &state.logs, "stdout", format!("读取进程输出失败：{error}"));
                    break;
                }
            }
        }
    });
}

pub(crate) fn spawn_output_reader<R>(
    reader: R,
    app: AppHandle,
    logs: Arc<Mutex<VecDeque<HarnessLog>>>,
    stream: &'static str,
    capture: Option<Arc<Mutex<String>>>,
) where
    R: Read + Send + 'static,
{
    std::thread::spawn(move || {
        let mut reader = BufReader::new(reader);
        let mut line = Vec::new();
        loop {
            line.clear();
            match reader.read_until(b'\n', &mut line) {
                Ok(0) => break,
                Ok(_) => {
                    let message = String::from_utf8_lossy(&line)
                        .trim_end_matches(['\r', '\n'])
                        .to_string();
                    if !message.is_empty() {
                        emit_log(&app, &logs, stream, message.clone());
                        if let Some(capture) = &capture {
                            if let Ok(mut buf) = capture.lock() {
                                buf.push_str(&message);
                                buf.push('\n');
                            }
                        }
                    }
                }
                Err(error) => {
                    emit_log(&app, &logs, stream, format!("读取进程输出失败：{error}"));
                    break;
                }
            }
        }
    });
}


pub(crate) fn set_last_error(state: &HarnessState, message: Option<String>) {
    if let Ok(mut error) = state.last_error.lock() {
        *error = message;
    }
}


pub(crate) fn set_exit_code(state: &HarnessState, code: Option<i32>) {
    if let Ok(mut exit_code) = state.last_exit_code.lock() {
        *exit_code = code;
    }
}


pub(crate) fn now_millis() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_millis() as i64)
        .unwrap_or(0)
}


pub(crate) fn touch_harness_activity(state: &HarnessState) {
    state.last_event_at.store(now_millis(), Ordering::Release);
}


pub(crate) fn snapshot(state: &HarnessState) -> HarnessStatus {
    let mut running = false;
    let mut pid = None;

    if let Ok(mut guard) = state.child.lock() {
        let mut finished = false;
        if let Some(child) = guard.as_mut() {
            match child.try_wait() {
                Ok(None) => {
                    running = true;
                    pid = Some(child.id());
                }
                Ok(Some(status)) => {
                    finished = true;
                    set_exit_code(state, status.code());
                }
                Err(error) => {
                    finished = true;
                    set_last_error(state, Some(format!("读取 dsh 状态失败：{error}")));
                }
            }
        }

        if finished {
            let _ = guard.take();
            state.port.store(0, Ordering::Relaxed);
            if let Ok(mut path) = state.dsh_path.lock() {
                *path = None;
            }
        }
    }

    let port = state.port.load(Ordering::Relaxed);
    // dsh >= 0.1.5 要求根路径带 launch token，否则 401。把 token 拼进对外
    // URL，前端 iframe 直接拿到可访问的地址；旧版 dsh 无 token，退化为干净 URL。
    let token = state
        .web_token
        .lock()
        .ok()
        .and_then(|token| token.clone());
    let url = running.then(|| match &token {
        Some(token) => format!("http://127.0.0.1:{port}/?token={token}"),
        None => format!("http://127.0.0.1:{port}"),
    });
    let dsh_path = if running {
        state.dsh_path.lock().ok().and_then(|path| {
            path.as_ref()
                .map(|path| path.to_string_lossy().into_owned())
        })
    } else {
        None
    };

    HarnessStatus {
        running,
        // 端口一经选定（无论 dsh 是否已就绪）就公开给前端，启动过程中即可
        // 显示当前端口；停止或退出后归零，前端显示 “—”。
        port: (port > 0).then_some(port),
        url,
        pid,
        dsh_path,
        // 本次进程实际加载的 profile：安全模式回退到 web 基线时与用户选择不同，
        // 前端据此提示「实际运行的是 web」。
        profile: running
            .then(|| {
                state
                    .running_profile
                    .lock()
                    .ok()
                    .map(|profile| profile.clone())
                    .filter(|profile| !profile.is_empty())
            })
            .flatten(),
        exit_code: state.last_exit_code.lock().ok().and_then(|code| *code),
        error: state.last_error.lock().ok().and_then(|error| error.clone()),
        last_event_at: {
            let timestamp = state.last_event_at.load(Ordering::Acquire);
            (timestamp > 0).then_some(timestamp)
        },
    }
}


pub(crate) fn stop_harness_inner(app: &AppHandle, state: &HarnessState) {
    let mut stopped_pid = None;
    if let Ok(mut guard) = state.child.lock() {
        if let Some(mut child) = guard.take() {
            let pid = child.id();
            stopped_pid = Some(pid);
            // 必须在杀进程之前标记：崩溃守护可能在 stop→start 的间隙轮询到退出，
            // 靠 PID 而不是易被清掉的 stop_requested 标志来识别受控停止。
            state.intentional_stop_pid.store(u64::from(pid), Ordering::Release);
            #[cfg(windows)]
            {
                let mut kill = hidden_command("taskkill");
                kill.args(["/PID", &child.id().to_string(), "/T", "/F"]);
                apply_no_window(&mut kill);
                let _ = kill.status();
            }
            #[cfg(unix)]
            {
                let _ = hidden_command("/bin/kill")
                    .args(["-TERM", &format!("-{}", child.id())])
                    .status();
            }
            let _ = child.kill();
            let _ = child.wait();
        }
    }

    state.port.store(0, Ordering::Relaxed);
    if let Ok(mut path) = state.dsh_path.lock() {
        *path = None;
    }
    // token 与具体进程绑定，进程没了旧 token 即失效，清空以便下次重新捕获。
    if let Ok(mut token) = state.web_token.lock() {
        *token = None;
    }
    set_exit_code(state, None);

    if let Some(pid) = stopped_pid {
        emit_log(
            app,
            &state.logs,
            "desk",
            format!("已停止 Harness（pid {pid}）"),
        );
    }
}


/// 清理 dsh 因被硬杀（如 desk 的 `taskkill /F /T`）而残留的锁文件。
///
/// `dsh-client-connection` 在启动时会通过 `dsh-atomic-write` 获取
/// `~/.dsh/.credentials.yaml.lock`（文件内容为该持有进程的 PID）。若进程在持有锁
/// 期间被强制杀死，锁文件不会释放；下一次 `dsh --profile web` 会在抢锁上阻塞约 30s
/// 后超时退出（`plugin tree failed to load ... timed out waiting for the writer lock`），
/// 表现为「Wall Harness 无法启动 / dsh 在 60 秒内未就绪」。
///
/// 在每次启动前，扫描已知会阻塞启动的锁文件：若其内嵌 PID 已不存在（进程已死），
/// 则删除该残留锁。PID 仍存活时绝不删除，避免误伤正在运行的 dsh。
fn cleanup_stale_dsh_locks(app: &AppHandle, logs: &Arc<Mutex<VecDeque<HarnessLog>>>) {
    let Some(home) = home_directory() else {
        return;
    };
    let dsh_dir = home.join(".dsh");
    if !dsh_dir.is_dir() {
        return;
    }
    // 已知会在硬杀后残留并阻塞启动的锁文件。
    let targets = [dsh_dir.join(".credentials.yaml.lock")];
    for lock in targets {
        if !lock.is_file() {
            continue;
        }
        let stale = match std::fs::read_to_string(&lock) {
            Ok(content) => match content.trim().parse::<u32>() {
                // 内容为持有者 PID：PID 已死即视为残留锁。
                Ok(pid) => !process_is_alive(pid),
                // 非 PID 格式：保守不删，避免误删未知锁格式。
                Err(_) => false,
            },
            Err(_) => false,
        };
        if stale {
            if std::fs::remove_file(&lock).is_ok() {
                emit_log(
                    app,
                    logs,
                    "desk",
                    format!("已清理残留的 dsh 锁文件：{}", lock.display()),
                );
            }
        }
    }
}

/// 工作台生效后启动 dsh，若 stderr 里出现「跳过 / 拒绝插件包」的版本不兼容信号，
/// 就把这台设备的现状回报给管控端（WORKSPACE 工单，管理员审核通过后才改公共配置）。
///
/// 只在「当前启用了工作台」时上报：普通 profile 模式没有工作台码可归属，它的不兼容
/// 已由配方导入链路（`import_recipe` → `compat::report_install_compat`）覆盖。
///
/// best-effort：上报失败只写调试日志，绝不能影响启动流程本身。
fn spawn_workspace_compat_report(app: &AppHandle, state: &HarnessState, profile: &str) {
    let workspace = state
        .active_workspace
        .lock()
        .map(|guard| guard.clone())
        .unwrap_or_default();
    if workspace.trim().is_empty() {
        return;
    }
    // 本次启动的 stderr 已在 spawn 前清空、由读取线程累积，这里拿到的就是这一轮的输出。
    let stderr = state
        .last_stderr
        .lock()
        .map(|guard| guard.clone())
        .unwrap_or_default();
    if stderr.trim().is_empty() {
        return;
    }
    let app = app.clone();
    let profile = profile.to_string();
    tauri::async_runtime::spawn(async move {
        if let Some(ticket) =
            crate::compat::report_workspace_incompatibility(&app, &stderr, &profile, &workspace).await
        {
            let _ = crate::util::log_debug(format!(
                "[compat] 工作台 {workspace} 版本不兼容已上报：工单 #{}（{}）",
                ticket.id, ticket.status
            ));
        }
    });
}

pub(crate) async fn start_harness_inner(
    app: &AppHandle,
    state: &HarnessState,
) -> Result<HarnessStatus, String> {
    // Serialize the check-and-spawn section. Double-clicking Start must never
    // create two dsh processes before the first one becomes healthy.
    let lifecycle_guard = state
        .lifecycle
        .lock()
        .map_err(|_| "无法锁定 Harness 生命周期状态。".to_string())?;
    let current = snapshot(state);
    if current.running {
        return Ok(current);
    }

    set_last_error(state, None);
    set_exit_code(state, None);

    let Some(command) = dsh_command(app) else {
        // 按用户选择的来源给出各自的补救路径，避免「明明装了系统 dsh 却说找不到」。
        let message = match runtime_mode(app) {
            RuntimeMode::Bundled => {
                "运行时来源选的是「内置 dsh」，但内置还没安装。请到 设置 → 更新 点「安装内置 dsh」，或把运行时来源改回「自动 / 系统 dsh」。"
            }
            RuntimeMode::System => {
                "运行时来源选的是「系统 dsh」，但 PATH / DSH_BIN 里没找到 dsh。请安装系统 dsh、设置 DSH_BIN，或把运行时来源改回「自动 / 内置 dsh」。"
            }
            RuntimeMode::Auto => {
                "未找到 dsh 可执行文件。请先点击“安装并启动”，或设置 DSH_BIN 环境变量。"
            }
        };
        set_last_error(state, Some(message.to_string()));
        emit_log(app, &state.logs, "desk", message);
        return Err(message.to_string());
    };
    link_dsh_to_path(app);

    let reaped_processes = reap_existing_dsh_web_processes(app);
    if !reaped_processes.is_empty() {
        emit_log(
            app,
            &state.logs,
            "desk",
            format!(
                "已清理本机残留的 dsh Web 服务进程：{}",
                reaped_processes
                    .iter()
                    .map(u32::to_string)
                    .collect::<Vec<_>>()
                    .join(", ")
            ),
        );
    }
    // 清理上一次被硬杀 dsh 残留的锁文件（否则本次会在抢锁上超时失败）。
    cleanup_stale_dsh_locks(app, &state.logs);

    // 从 PORT_START 起逐步探测可用端口；被占用时记录日志，便于用户了解
    // 为什么最终使用的不是默认端口 3080。
    let mut chosen_port = None;
    for port in PORT_START..=PORT_END {
        if is_port_available(port) {
            chosen_port = Some(port);
            break;
        }
        emit_log(
            app,
            &state.logs,
            "desk",
            format!("端口 {port} 已被占用，尝试下一个端口…"),
        );
    }
    let Some(port) = chosen_port else {
        let message = "3080–3099 端口均不可用，请释放端口后重试。";
        set_last_error(state, Some(message.to_string()));
        emit_log(app, &state.logs, "desk", message);
        return Err(message.to_string());
    };
    if port != PORT_START {
        emit_log(
            app,
            &state.logs,
            "desk",
            format!("默认端口 {PORT_START} 被占用，本次使用端口 {port}"),
        );
    }
    // dsh 的 webserver 端口不受 --port 控制，仅默认绑定 3080；改用其他端口
    // 时必须通过 cordis patch 覆盖 webserver 配置。老版本 dsh 可能不支持
    // --patch，此时只能提示用户释放默认端口。
    let port_patch = if port != PORT_START && dsh_supports_patch_for_command(&command) {
        match write_webserver_port_patch(app, port) {
            Some(patch) => {
                emit_log(
                    app,
                    &state.logs,
                    "desk",
                    format!("已写入端口配置（{port}）：{}", patch.display()),
                );
                Some(patch)
            }
            None => {
                emit_log(app, &state.logs, "desk", "写入端口配置文件失败，将按 dsh 默认端口启动。");
                None
            }
        }
    } else {
        None
    };
    // 端口一经选定立即公开，前端状态轮询即可在启动过程中显示当前端口。
    state.port.store(port, Ordering::Relaxed);

    // 安全模式（手动开关 或 崩溃自动触发）：以干净的 web 基线 profile 启动，
    // 绕过自定义/实验性 profile，便于插件或配置损坏时恢复。非安全态使用用户所选
    // 的 profile（默认 web）。
    let safe = state.safe_mode.load(Ordering::Acquire) || state.safe_mode_auto.load(Ordering::Acquire);
    let profile = if safe {
        "web".to_string()
    } else {
        state
            .active_profile
            .lock()
            .map(|guard| guard.clone())
            .unwrap_or_else(|_| "web".to_string())
    };
    // 记录本次实际启动用的 profile：安全模式会把 profile 强制拉回 web 基线，
    // 前端要靠它区分「用户选的」与「真正在跑的」，否则界面显示的当前 Profile
    // 与 Harness 实际加载的可能不是同一个。
    if let Ok(mut guard) = state.running_profile.lock() {
        *guard = profile.clone();
    }
    // 假定为 web 型 profile：统一带 --port / --no-open 启动并走 web 探活。
    // 若 dsh 因 `unknown option '--port'` 立即退出（CLI 型 profile，如 wall-acp /
    // tui），会在探活阶段探测到并优雅停止、置 last_profile_is_web=false，崩溃守护
    // 据此跳过自愈（CLI 型被本应用优雅停止不算崩溃）。名字启发式（含 web 才当 web）
    // 曾把 `wall` 误判成非 web，故改为运行时探测。
    state.last_profile_is_web.store(true, Ordering::Release);
    if safe {
        emit_log(
            app,
            &state.logs,
            "desk",
            "安全模式：以干净的 web 基线 profile 启动 Harness。",
        );
    } else {
        emit_log(app, &state.logs, "desk", format!("以 profile「{profile}」启动 Harness。"));
    }

    // 启动前清空上一次的 stderr 累积，供本次启动实时判断 profile 类型；
    // 同时复位 web 信号标志（dsh web: 出现 / 有过 stdout 输出）。
    if let Ok(mut buf) = state.last_stderr.lock() {
        buf.clear();
    }
    state.web_server_announced.store(false, Ordering::Release);
    // 每次启动递增代际号：被强杀进程遗留的 stdout 读取线程会因代际过期而
    // 拒绝再写入 web_token / 端口，避免旧 token 污染新进程导致探活 401、自愈
    // 卡死。同时清空上一代残留的 token，使新进程的读取线程能重新捕获自己的
    // 真实 token（token 只在 guard 为 None 时写入，不清空则永远用旧 token）。
    let epoch = state.harness_epoch.fetch_add(1, Ordering::AcqRel) + 1;
    if let Ok(mut guard) = state.web_token.lock() {
        *guard = None;
    }
    let stderr_capture = state.last_stderr.clone();

    // 工作台隔离层：工作台共享归属 profile 的依赖，但启用插件 / 技能 / 会话相互隔离，
    // 隔离由物化时生成的 cordis patch 层（--patch）兑现。安全模式下不套用工作台，
    // 始终以干净的 web 基线恢复。
    let mut workspace_patches: Vec<PathBuf> = Vec::new();
    let workspace_code = if safe {
        String::new()
    } else {
        state
            .active_workspace
            .lock()
            .map(|guard| guard.clone())
            .unwrap_or_default()
    };
    if !safe {
        if !workspace_code.trim().is_empty() {
            match crate::workspace::workspace_patch_path(workspace_code.clone()) {
                Some(patch) => {
                    workspace_patches.push(PathBuf::from(patch));
                    emit_log(
                        app,
                        &state.logs,
                        "desk",
                        format!("以工作台「{workspace_code}」启动（隔离层已附加）。"),
                    );
                }
                None => {
                    emit_log(
                        app,
                        &state.logs,
                        "desk",
                        format!("工作台「{workspace_code}」尚未物化，按普通 profile 启动。"),
                    );
                }
            }
        }
    }

    let client_id = crate::cloud::local_client_id(app);
    let mut child = spawn_dsh_with_patches(
        &command,
        &profile,
        port,
        port_patch.as_deref(),
        &workspace_patches,
        app,
        &workspace_code,
        &client_id,
    )
    .map_err(|error| {
        state.port.store(0, Ordering::Relaxed);
        let message = format!("启动 dsh 失败：{error}");
        set_last_error(state, Some(message.clone()));
        message
    })?;
    let pid = child.id();
    let stdout = child.stdout.take();
    let stderr = child.stderr.take();

    if let Ok(mut guard) = state.child.lock() {
        *guard = Some(child);
    } else {
        let message = "无法锁定 Harness 状态。".to_string();
        set_last_error(state, Some(message.clone()));
        return Err(message);
    }
    if let Ok(mut path) = state.dsh_path.lock() {
        *path = Some(command.program.clone());
    }

    if let Some(stdout) = stdout {
        spawn_stdout_token_reader(stdout, app.clone(), state.clone(), epoch);
    }
    if let Some(stderr) = stderr {
        spawn_output_reader(stderr, app.clone(), state.logs.clone(), "stderr", Some(stderr_capture));
    }

    // The process is now registered. Release the guard while waiting for the
    // HTTP server; another Start call will observe the live child and return
    // its status instead of spawning a duplicate.
    drop(lifecycle_guard);

    let url = format!("http://127.0.0.1:{port}");
    emit_log(
        app,
        &state.logs,
        "desk",
        format!("正在启动 dsh（pid {pid}）：{url}"),
    );

    // 健康检查只探本机回环地址（http://127.0.0.1:{port}）。若用户环境配置了
    // HTTP(S)_PROXY（例如指向某个本地代理），reqwest 默认会把这次请求也交给代理，
    // 而代理通常无法转发回环地址，导致探活永远拿不到 200、Harness 被误判为启动失败。
    // 显式禁用该客户端的代理，保证本地探活直连。
    // 普通健康检查客户端：旧版 dsh（无鉴权）根路径直接 200。
    let client = reqwest::Client::builder()
        .timeout(Duration::from_millis(1200))
        .no_proxy()
        .build()
        .map_err(|error| format!("创建健康检查客户端失败：{error}"))?;
    // 鉴权版探测客户端：不跟随重定向。带 token 的根路径校验通过后服务端
    // 返回 303（Set-Cookie → Location: /），以 303 作为「鉴权可用」信号。
    let auth_client = reqwest::Client::builder()
        .timeout(Duration::from_millis(1200))
        .no_proxy()
        .redirect(reqwest::redirect::Policy::none())
        .build()
        .map_err(|error| format!("创建鉴权健康检查客户端失败：{error}"))?;
    // 冷启动时 dsh 可能需要构建 client bundles，耗时可能超过 60s；放宽到
    // 120s 避免把仍在初始化的 dsh 误杀（误杀会清空构建缓存、下次仍超时）。
    let deadline = Instant::now() + Duration::from_secs(120);
    let start = Instant::now();
    let mut last_detail_log = Instant::now() - Duration::from_secs(10);

    loop {
        if !snapshot(state).running {
            // 进程已退出：稍等确保 stderr 已被读取线程刷完，再判断是否为 CLI 型
            // profile（dsh 不认 --port 会打印 `unknown option` 并立即退出）。
            tokio::time::sleep(Duration::from_millis(400)).await;
            let is_cli = state
                .last_stderr
                .lock()
                .map(|buf| buf.contains("unknown option"))
                .unwrap_or(false);
            if is_cli {
                // CLI 型 profile 被本应用优雅停止：置 last_profile_is_web=false，
                // 崩溃自愈守护据此跳过自动重启/安全模式，避免崩溃循环。
                state.last_profile_is_web.store(false, Ordering::Release);
                let message = format!(
                    "profile「{profile}」不是 web 类型（CLI 型），本应用无法内嵌其界面；如确需使用请在终端直接运行 dsh。"
                );
                set_last_error(state, Some(message.clone()));
                emit_log(app, &state.logs, "desk", &message);
                return Err(message);
            }
            let message = "dsh 启动后立即退出，请查看日志获取详细信息。".to_string();
            // 工作台场景：多半是工作台配的插件包与本机 dsh 版本不兼容，回报给管控端。
            spawn_workspace_compat_report(app, state, &profile);
            set_last_error(state, Some(message.clone()));
            emit_log(app, &state.logs, "desk", &message);
            return Err(message);
        }

        // 注意：dsh 启动期可能在 stderr 打印 `skipping profile bundle "<name>"`
        // （某插件与当前 dsh 不兼容被跳过）。这**不是**"无法内嵌"的判定依据——被
        // 跳过的可能只是某个附加插件（如 wall 里的 dshmarket），profile 核心的 Web
        // 服务仍会正常起来并打印 `dsh web:`；只有被跳过的是 profile 自身的 UI bundle
        // （如 dsh-tui）时，它才真正不提供 Web。因此这里不做任何拦截，放行给下面基于
        // `web_server_announced` 的宽限/兜底判定统一裁决。该 stderr 行本身已由读取器
        // 记入运行日志，用户可在日志里看到具体被跳过了哪个插件。

        // 宽限判定：启动已超过 NON_WEB_PROBE_GRACE_SECS，但 dsh 从未打印过
        // `dsh web:` 这一行——说明这个 profile 没有以 Web 服务模式启动、本应用无法
        // 内嵌其界面。dsh 一旦就绪，必然自己打印 `dsh web: http://127.0.0.1:<port>/`
        // 并带上真实端口与鉴权 token，这是 dsh 直接给出的权威信号，无需再主动探测
        // 端口。覆盖两类情况：纯终端/TUI 型 profile（tui / wall-acp），以及 Web
        // 依赖未能正常启动的 profile（如 wall-web 在本机静默挂起、永不打印此行）。
        // 与"插件包不兼容"信号互补：后者秒级确定，这里覆盖"兼容但确实没起 Web"的
        // 情形。置 last_profile_is_web=false 使崩溃自愈守护跳过自动重启/安全模式，
        // 避免把永不就绪的进程空转。
        let non_web_by_grace = Instant::now().duration_since(start)
            >= Duration::from_secs(NON_WEB_PROBE_GRACE_SECS)
            && !state.web_server_announced.load(Ordering::Acquire);
        if non_web_by_grace {
            state.last_profile_is_web.store(false, Ordering::Release);
            let message = format!(
                "profile「{profile}」在 {NON_WEB_PROBE_GRACE_SECS} 秒内未以 Web 服务模式启动（dsh 未输出 `dsh web:` 行），本应用无法内嵌其界面。可能是终端 / TUI 型 profile，或其 Web 服务未能正常启动；如需使用请在终端直接运行 dsh 排查。"
            );
            stop_harness_inner(app, state);
            set_last_error(state, Some(message.clone()));
            emit_log(app, &state.logs, "desk", &message);
            return Err(message);
        }

        // 每轮用 dsh 实际监听端口构造探活 URL：dsh 可能忽略我们传入的 --port，
        // 改用自身默认端口（如内置 web 默认 3080），此时 stdout 读取器已把真实
        // 端口写回 state.port，必须用实时值才能保证探活 / 内嵌端口匹配。
        let url = format!("http://127.0.0.1:{}", state.port.load(Ordering::Relaxed));

        // token 由 stdout 读取器异步写入；每轮取最新值，决定走鉴权探测还是
        // 旧版 200 探测。token 在服务就绪后才打印，故出现即接近可用。
        let token = state
            .web_token
            .lock()
            .ok()
            .and_then(|token| token.clone());
        // 探活明细：用于诊断「进程活但不就绪」。
        let (ready, detail): (bool, String) = match &token {
            Some(token) => {
                let probe = format!("{url}/?token={token}");
                match auth_client.get(&probe).send().await {
                    Ok(response) if response.status() == reqwest::StatusCode::SEE_OTHER => {
                        (true, "auth 303".to_string())
                    }
                    Ok(response) => (
                        false,
                        format!("已捕获 token，但 /?token=T 返回 {}", response.status()),
                    ),
                    Err(error) => (false, format!("auth 探活失败：{error}")),
                }
            }
            None => match client.get(&url).send().await {
                Ok(response) if response.status().is_success() => (true, "root 200".to_string()),
                Ok(response) if response.status() == reqwest::StatusCode::UNAUTHORIZED => (
                    false,
                    "root 返回 401（鉴权版 dsh 已响应，但 stdout 尚未捕获 token）".to_string(),
                ),
                Ok(response) => (false, format!("root 返回 {}", response.status())),
                Err(error) => (false, format!("root 探活失败：{error}")),
            },
        };

        if ready {
            emit_log(app, &state.logs, "desk", format!("Harness 已就绪：{url}"));
            // 服务能起来，但工作台的某些插件包可能已被 dsh 跳过（stderr 里有
            // `skipping profile bundle`）：对用户是「插件没生效」，对管控端是区间配错。
            spawn_workspace_compat_report(app, state, &profile);
            return Ok(snapshot(state));
        }

        // 每 ~5s 记录一次探活明细，便于定位「活而不就绪」的根因。
        if Instant::now().duration_since(last_detail_log) >= Duration::from_secs(5) {
            emit_log(app, &state.logs, "desk", format!("dsh 探活中（{detail}）"));
            last_detail_log = Instant::now();
        }

        if Instant::now() >= deadline {
            // 120s 仍未就绪。若 dsh 从未输出 `dsh web:` 这一行，说明它根本没以 Web
            // 服务模式启动——本应用无法内嵌。dsh 就绪时必然自己打印 `dsh web:` 并带
            // 上真实端口，无需主动探测端口。置 last_profile_is_web=false 使崩溃自愈
            // 守护跳过自动重启/安全模式，避免对永不就绪的进程反复拉起（最多近 10 分钟）。
            // Web 冷构建较慢的 profile 已享满 120s 宽限，不会被误判。
            if !state.web_server_announced.load(Ordering::Acquire) {
                state.last_profile_is_web.store(false, Ordering::Release);
                let message = format!(
                    "profile「{profile}」在 120 秒内未以 Web 服务模式启动（dsh 未输出 `dsh web:` 行），本应用无法内嵌其界面。可能是终端 / TUI 型 profile，或其 Web 服务未能正常启动；如需使用请在终端直接运行 dsh 排查。"
                );
                stop_harness_inner(app, state);
                set_last_error(state, Some(message.clone()));
                emit_log(app, &state.logs, "desk", &message);
                return Err(message);
            }
            let message = format!("dsh 在 120 秒内未就绪：{url}（{detail}）");
            stop_harness_inner(app, state);
            set_last_error(state, Some(message.clone()));
            emit_log(app, &state.logs, "desk", &message);
            return Err(message);
        }

        tokio::time::sleep(Duration::from_millis(400)).await;
    }
}


pub const MAX_SEEN_INTERACTIONS: usize = 256;

/// 崩溃自愈守护在放弃前最多自动重启的次数；超过后停止自愈并提示用户检查日志，
/// 避免对持续崩溃的进程无限拉起（restart loop）。
pub(crate) const MAX_AUTO_RESTARTS: u16 = 5;
// 连续崩溃达到该阈值即自动进入安全模式（以干净的 web 基线 profile 重启），
// 避免被自定义/实验性插件拖垮；尚未到 MAX_AUTO_RESTARTS 上限，便于继续自愈。
pub(crate) const SAFE_MODE_CRASH_THRESHOLD: u16 = 2;
// 宽限时间：启动后超过该时长仍未见到 dsh 打印的 `dsh web:` 行，即判定为"非 Web
// profile"（纯终端/TUI 型，或 Web 依赖起不来的 profile，如 tui / wall-acp /
// wall-web），快速失败而非空转。dsh 一旦以 Web 模式就绪必然打印 `dsh web:` 并带上
// 真实端口与 token，这是 dsh 直接给出的信号，无需再探测端口。取值需在"快速失败"
// 与"不误杀慢冷构建的 Web profile"之间权衡：Web 冷构建（dsh 更新后首次启动需构建
// client bundles）可能超过 60s，故这里留 60s 余量；若你的环境 Web 冷构建经常更慢，
// 可上调此值（最大不宜超过下方 readiness deadline 的 120s）。
pub(crate) const NON_WEB_PROBE_GRACE_SECS: u64 = 60;


/// Start the background watcher that tails the Harness's live event streams
/// (`/api/events.mux` + `/api/events.host`) and turns "needs interaction" and
/// "task completed" into a dock badge and a system notification.
pub(crate) fn spawn_task_watcher(app: AppHandle, state: HarnessState) {
    tauri::async_runtime::spawn(async move {
        loop {
            let port = state.port.load(Ordering::Relaxed);
            if port == 0 {
                tokio::time::sleep(Duration::from_secs(1)).await;
                continue;
            }
            let base = format!("ws://127.0.0.1:{port}");
            let _ = watch_harness_events(
                &app,
                &state,
                &format!("{base}/api/events.mux"),
                &format!("{base}/api/events.host"),
            )
            .await;
            tokio::time::sleep(Duration::from_millis(1500)).await;
        }
    });
}

/// 崩溃自愈守护：监控 Harness 子进程，当它不是用户主动停止而退出时自动重启，
/// 采用指数退避、最多 `MAX_AUTO_RESTARTS` 次；超限后停止自愈并提示用户检查日志。
///
/// 自愈动作通过系统通知中心告知用户（见 `notify_system`，走原生 OS 通知，
/// 与业界桌面客户端一致，不依赖任何外部通知插件）。守护本身只负责"拉起"，
/// 真正的启动逻辑复用 `start_harness_inner`，因此端口探测、健康检查、日志
/// 全部沿用既有路径，不会重复实现一套启动流程。
/// 判断一次子进程退出是否属于受控操作（用户停止 / profile 或工作台切换 / 更新）。
/// PID 是主判据：受控重启会在 stop→start 间隙清掉 `stop_requested`，守护轮询不能
/// 只看那个标志，否则会把切换误判成异常退出并触发自愈与安全模式。
fn is_controlled_exit(watched_pid: u32, intentional_pid: u64, stop_requested: bool) -> bool {
    stop_requested || (watched_pid != 0 && u64::from(watched_pid) == intentional_pid)
}

pub(crate) fn spawn_crash_supervisor(app: AppHandle, state: HarnessState) {
    tauri::async_runtime::spawn(async move {
        loop {
            // 没有活跃子进程时轻量轮询，避免空转占用。同时记下本次要守护的 PID：
            // 受控停止会在杀进程前把同一个 PID 写进 intentional_stop_pid。
            let current = snapshot(&state);
            if !current.running {
                tokio::time::sleep(Duration::from_secs(1)).await;
                continue;
            }
            let watched_pid = current.pid.unwrap_or(0);
            // 子进程存活中：轮询等待其退出（不持锁，避免阻塞启动 / 停止路径）。
            while snapshot(&state).running {
                tokio::time::sleep(Duration::from_millis(500)).await;
            }
            // 受控退出（用户停止 / profile 或工作台切换 / 更新 / 探活超时）不自愈。
            // PID 比对是主判据：restart_harness 在 stop→start 间隙会清掉 stop_requested，
            // 只看那个标志会把受控切换误判为异常退出，弹出"崩溃后已恢复"。PID 不会受
            // 标志清零时序影响；新进程若真的崩溃，其 PID 与旧标记不同，仍会计入自愈。
            let intentional_pid = state.intentional_stop_pid.load(Ordering::Acquire);
            if is_controlled_exit(
                watched_pid,
                intentional_pid,
                state.stop_requested.load(Ordering::Acquire),
            ) {
                emit_log(
                    &app,
                    &state.logs,
                    "desk",
                    format!("Harness（pid {watched_pid}）为受控停止/重启，跳过崩溃自愈。"),
                );
                continue;
            }
            // 非 web 型 profile（CLI 型）启动后即被本应用优雅停止，不算崩溃，
            // 不累加计数、不自动重启、不进安全模式。
            if !state.last_profile_is_web.load(Ordering::Acquire) {
                emit_log(
                    &app,
                    &state.logs,
                    "desk",
                    "非 web 型 profile 已停止，跳过崩溃自愈。",
                );
                continue;
            }
            // 非预期退出 → 自愈：先累加崩溃计数，再退避重启。
            let crashes = state.consecutive_crashes.fetch_add(1, Ordering::AcqRel) + 1;
            let english = current_language(&state) == "en";
            let title = if english {
                "Harness stopped unexpectedly"
            } else {
                "Harness 异常退出"
            };
            // 连续崩溃达到阈值：自动进入安全模式，以干净的 web 基线 profile 重启，
            // 避免被自定义/实验性插件拖垮；用户下次手动启动成功后会自动退出安全模式。
            if crashes >= SAFE_MODE_CRASH_THRESHOLD && !state.safe_mode_auto.load(Ordering::Acquire) {
                state.safe_mode_auto.store(true, Ordering::Release);
                let auto_body = if english {
                    "Harness kept crashing; it will restart in Safe Mode. Turn it off in Settings."
                } else {
                    "Harness 反复异常退出，已自动以安全模式重启；可在设置中关闭安全模式。"
                };
                notify_system(&app, &state, title, auto_body);
                emit_log(
                    &app,
                    &state.logs,
                    "desk",
                    "Harness 反复崩溃，已自动切换到安全模式（干净 web 基线 profile）。",
                );
            }
            let body = if english {
                format!(
                    "Wall Harness will restart automatically (attempt {crashes}/{MAX_AUTO_RESTARTS})."
                )
            } else {
                format!("Wall Harness 将自动重启（第 {crashes}/{MAX_AUTO_RESTARTS} 次）。")
            };
            notify_system(&app, &state, title, &body);
            emit_log(
                &app,
                &state.logs,
                "desk",
                format!("Harness 异常退出，正在自动重启（第 {crashes}/{MAX_AUTO_RESTARTS} 次）…"),
            );
            if crashes >= MAX_AUTO_RESTARTS {
                let give_up = if english {
                    "Harness keeps stopping. Automatic restart is disabled — check the logs."
                } else {
                    "Harness 反复异常退出，已停止自动重启，请检查日志。"
                };
                notify_system(&app, &state, title, give_up);
                emit_log(&app, &state.logs, "desk", "Harness 反复崩溃，已停止自动重启。");
                // 挂起自愈，直到用户手动启动成功（running 重新为真）再恢复计数。
                loop {
                    if snapshot(&state).running {
                        state.consecutive_crashes.store(0, Ordering::Release);
                        break;
                    }
                    tokio::time::sleep(Duration::from_secs(2)).await;
                }
                continue;
            }
            // 指数退避：1s、2s、4s、8s（封顶 8s）。
            let backoff = Duration::from_secs(1)
                .mul_f64(2_f64.powi((crashes as i32) - 1))
                .min(Duration::from_secs(8));
            tokio::time::sleep(backoff).await;
            // 退避期间若发生退出 / 受控维护，放弃本次拉起，避免与关机竞态。
            if state.stop_requested.load(Ordering::Acquire) {
                continue;
            }
            // 仅当本次自动拉起真正成功（端口探测/健康检查通过）才通知前端「已恢复」，
            // 避免拉起失败时（例如端口仍被旧进程占用）误报恢复。
            if start_harness_inner(&app, &state).await.is_ok() {
                let _ = app.emit(
                    "harness-recovered",
                    serde_json::json!({
                        "crashes": crashes,
                        "safe_mode": state.safe_mode_auto.load(Ordering::Acquire),
                    }),
                );
            }
        }
    });
}


/// Keep both WebSocket downlinks open for as long as they last. Returns when
/// either stream closes or fails; the caller reconnects after a short pause.
pub(crate) async fn watch_harness_events(
    app: &AppHandle,
    state: &HarnessState,
    mux_url: &str,
    host_url: &str,
) -> Result<(), String> {
    let (mut mux, _) = connect_async(mux_url).await.map_err(|error| error.to_string())?;
    let (mut host, _) = connect_async(host_url).await.map_err(|error| error.to_string())?;
    let mut running_sessions = HashMap::new();
    let mut seen_interactions = VecDeque::new();
    loop {
        tokio::select! {
            frame = mux.next() => {
                match frame {
                    Some(Ok(message)) => {
                        touch_harness_activity(state);
                        if let Ok(text) = message.to_text() {
                            handle_mux_frame(app, state, text, &mut seen_interactions);
                        }
                    }
                    Some(Err(error)) => return Err(error.to_string()),
                    None => return Ok(()),
                }
            }
            frame = host.next() => {
                match frame {
                    Some(Ok(message)) => {
                        touch_harness_activity(state);
                        if let Ok(text) = message.to_text() {
                            handle_host_frame(app, state, text, &mut running_sessions);
                        }
                    }
                    Some(Err(error)) => return Err(error.to_string()),
                    None => return Ok(()),
                }
            }
        }
    }
}


pub(crate) fn handle_mux_frame(
    app: &AppHandle,
    state: &HarnessState,
    text: &str,
    seen_interactions: &mut VecDeque<String>,
) {
    let Ok(envelope) = serde_json::from_str::<serde_json::Value>(text) else {
        return;
    };
    let Some(payload) = envelope.get("payload") else {
        return;
    };
    let Some(event_type) = payload.get("type").and_then(|value| value.as_str()) else {
        return;
    };
    match event_type {
        "question/requested" => {
            let body = payload
                .get("questions")
                .and_then(|value| value.as_array())
                .and_then(|items| items.first())
                .and_then(|item| item.get("question"))
                .and_then(|value| value.as_str())
                .unwrap_or_default()
                .to_string();
            let rpc_id = envelope.get("rpcId").and_then(|value| value.as_str()).unwrap_or("");
            let key = interaction_key(payload, rpc_id);
            if is_new_interaction(seen_interactions, &key) {
                on_needs_interaction(app, state, "question", Some(body.as_str()));
            }
        }
        "approval/requested" => {
            let rpc_id = envelope.get("rpcId").and_then(|value| value.as_str()).unwrap_or("");
            let key = interaction_key(payload, rpc_id);
            if is_new_interaction(seen_interactions, &key) {
                on_needs_interaction(app, state, "approval", None);
            }
        }
        _ => {}
    }
}


pub(crate) fn handle_host_frame(
    app: &AppHandle,
    state: &HarnessState,
    text: &str,
    running_sessions: &mut HashMap<String, bool>,
) {
    let Ok(envelope) = serde_json::from_str::<serde_json::Value>(text) else {
        return;
    };
    let Some(payload) = envelope.get("payload") else {
        return;
    };
    if payload.get("type").and_then(|value| value.as_str()) != Some("host/session-status") {
        return;
    }
    let running = payload.get("running").and_then(|value| value.as_bool()).unwrap_or(false);
    let Some(session_id) = payload.get("sessionId").and_then(|value| value.as_str()) else {
        return;
    };
    if session_id.is_empty() {
        return;
    }
    let previous = running_sessions.insert(session_id.to_string(), running);
    if previous == Some(true) && !running {
        on_task_completed(app, state, session_id);
    }
}


/// Stable dedup key for a pending interaction: approval id when present,
/// otherwise the first question id, otherwise the wire rpcId. Survives
/// reconnect replay (the harness re-emits still-pending requests).
pub fn interaction_key(payload: &serde_json::Value, rpc_id: &str) -> String {
    if let Some(approval_id) = payload.get("approvalId").and_then(|value| value.as_str()) {
        return format!("a:{approval_id}");
    }
    if let Some(question_id) = payload
        .get("questions")
        .and_then(|value| value.as_array())
        .and_then(|items| items.first())
        .and_then(|item| item.get("id"))
        .and_then(|value| value.as_str())
    {
        return format!("q:{question_id}");
    }
    format!("q:{rpc_id}")
}


pub fn is_new_interaction(seen: &mut VecDeque<String>, key: &str) -> bool {
    if seen.iter().any(|entry| entry == key) {
        return false;
    }
    seen.push_back(key.to_string());
    while seen.len() > MAX_SEEN_INTERACTIONS {
        seen.pop_front();
    }
    true
}


pub(crate) fn window_is_focused(app: &AppHandle) -> bool {
    app.get_webview_window("main")
        .and_then(|window| window.is_focused().ok())
        .unwrap_or(false)
}


pub(crate) fn raise_attention(app: &AppHandle, state: &HarnessState, title: &str, body: &str) {
    let count = state.pending_attention.fetch_add(1, Ordering::AcqRel) + 1;
    if let Some(window) = app.get_webview_window("main") {
        let _ = window.set_badge_count(Some(count));
    }
    let _ = app.notification().builder().title(title).body(body).show();
}

/// 系统通知（OS 通知中心）。与业界桌面客户端一致，直接走 Tauri 通知插件，
/// 不经由任何外部通知插件 / 服务（例如 SMTP / 飞书 webhook 类桥接）。
/// 仅在用户开启了系统通知总开关时弹出，尊重用户的静默偏好。
pub(crate) fn notify_system(app: &AppHandle, state: &HarnessState, title: &str, body: &str) {
    if !state.notify_enabled.load(Ordering::Acquire) {
        return;
    }
    let _ = app.notification().builder().title(title).body(body).show();
}


/// 前端触发的系统通知入口：用于 Harness 启停、备份完成、插件卸载、Profile 删除、
/// 配方导入等生命周期事件，在网页 toast 之外补一条系统级通知。
/// 门控与 on_task_completed 一致：仅在系统通知总开关开启、且主窗口未聚焦时弹出，
/// 尊重用户「不打扰正在使用的我」的偏好。
#[tauri::command]
pub(crate) fn notify_user(app: AppHandle, state: State<'_, HarnessState>, title: String, body: String) {
    if !state.notify_enabled.load(Ordering::Acquire) {
        return;
    }
    if window_is_focused(&app) {
        return;
    }
    let _ = app.notification().builder().title(&title).body(&body).show();
}


/// The shell's chosen UI language ("zh" or "en"), synced from the frontend.
pub(crate) fn current_language(state: &HarnessState) -> String {
    state
        .language
        .lock()
        .map(|language| language.clone())
        .unwrap_or_else(|_| "zh".to_string())
}


pub(crate) fn on_needs_interaction(app: &AppHandle, state: &HarnessState, kind: &str, question: Option<&str>) {
    if !state.notify_enabled.load(Ordering::Acquire) || !state.notify_interaction.load(Ordering::Acquire) {
        return;
    }
    if window_is_focused(app) {
        return;
    }
    let english = current_language(state) == "en";
    let (title, body) = match (kind, english) {
        ("question", true) => ("Needs your input", question.unwrap_or("Harness is waiting for your answer")),
        ("question", false) => ("需要你的输入", question.unwrap_or("Harness 正在等待你的回答")),
        ("approval", true) => ("Needs your approval", "Harness needs your approval to continue"),
        _ => ("需要你的批准", "Harness 需要你的批准才能继续"),
    };
    raise_attention(app, state, title, body);
}


pub(crate) fn on_task_completed(app: &AppHandle, state: &HarnessState, session_id: &str) {
    if !state.notify_enabled.load(Ordering::Acquire) || !state.notify_task_completed.load(Ordering::Acquire) {
        return;
    }
    if window_is_focused(app) {
        return;
    }
    let english = current_language(state) == "en";
    let title = if english { "Task completed" } else { "任务已完成" };
    let body = if session_id.is_empty() {
        if english {
            "The Harness finished a task".to_string()
        } else {
            "Harness 已完成一项任务".to_string()
        }
    } else if english {
        format!("Session {session_id} finished its task")
    } else {
        format!("会话 {session_id} 已完成任务")
    };
    raise_attention(app, state, title, &body);
}


pub(crate) fn clear_badge<R: tauri::Runtime>(app: &AppHandle<R>, state: &HarnessState) {
    state.pending_attention.store(0, Ordering::Release);
    if let Some(window) = app.get_webview_window("main") {
        let _ = window.set_badge_count(None);
    }
}


#[tauri::command]
pub(crate) fn harness_status(state: State<'_, HarnessState>) -> HarnessStatus {
    snapshot(&state)
}


#[tauri::command]
pub(crate) fn set_notification_prefs(
    state: State<'_, HarnessState>,
    enabled: bool,
    task_completed: bool,
    interaction: bool,
) {
    state.notify_enabled.store(enabled, Ordering::Release);
    state.notify_task_completed.store(task_completed, Ordering::Release);
    state.notify_interaction.store(interaction, Ordering::Release);
}


#[tauri::command]
pub(crate) fn notification_prefs(state: State<'_, HarnessState>) -> NotificationPrefsView {
    NotificationPrefsView {
        enabled: state.notify_enabled.load(Ordering::Acquire),
        task_completed: state.notify_task_completed.load(Ordering::Acquire),
        interaction: state.notify_interaction.load(Ordering::Acquire),
    }
}


#[tauri::command]
pub(crate) fn set_language(app: AppHandle, state: State<'_, HarnessState>, language: String) {
    let language = if language == "en" { "en" } else { "zh" };
    let changed = {
        let Ok(mut current) = state.language.lock() else {
            return;
        };
        if *current == language {
            false
        } else {
            *current = language.to_string();
            true
        }
    };
    if !changed {
        return;
    }
    // Rebuild the tray menu so its labels follow the new language.
    #[cfg(feature = "tray-icon")]
    {
        let _ = app.remove_tray_by_id("main-tray");
        if let Err(error) = build_tray(&app, language) {
            emit_log(&app, &state.logs, "desk", format!("重建托盘菜单失败：{error}"));
        }
    }
}


pub(crate) fn open_directory(path: &Path) -> Result<(), String> {
    fs::create_dir_all(path).map_err(|error| format!("创建目录失败：{error}"))?;
    #[cfg(target_os = "macos")]
    let result = hidden_command("open").arg(path).status();
    #[cfg(target_os = "windows")]
    let result = hidden_command("explorer.exe").arg(path).status();
    #[cfg(target_os = "linux")]
    let result = hidden_command("xdg-open").arg(path).status();
    result
        .map_err(|error| format!("打开目录失败：{error}"))?
        .success()
        .then_some(())
        .ok_or_else(|| "打开目录失败。".to_string())
}


#[tauri::command]
pub(crate) fn set_safe_mode(state: State<'_, HarnessState>, enabled: bool) {
    state.safe_mode.store(enabled, Ordering::Release);
}


/// 枚举本机可用的 dsh profile：扫描 `$DSH_HOME/profiles/` 下的子目录（排除共享的
/// `node_modules`），并保证内置的 `web` 基线始终在列。profile 名即 `dsh --profile <name>`
/// 的参数，前端据此提供切换下拉框。
pub(crate) fn list_profiles_inner() -> Vec<String> {
    // dsh 的 home 是 ~/.dsh（Windows 上为 %USERPROFILE%\.dsh），DSH_HOME 优先。
    let dsh_home = if let Some(home) = env::var_os("DSH_HOME") {
        PathBuf::from(home)
    } else if let Some(home) = home_directory() {
        home.join(".dsh")
    } else {
        PathBuf::from(".dsh")
    };
    let profiles_dir = dsh_home.join("profiles");
    let mut profiles: Vec<String> = Vec::new();
    if let Ok(entries) = std::fs::read_dir(&profiles_dir) {
        for entry in entries.flatten() {
            if let Ok(file_type) = entry.file_type() {
                if file_type.is_dir() {
                    let name = entry.file_name().to_string_lossy().into_owned();
                    if name != "node_modules" {
                        profiles.push(name);
                    }
                }
            }
        }
    }
    if !profiles.iter().any(|p| p == "web") {
        profiles.push("web".to_string());
    }
    profiles.sort();
    // 把内置 web 基线排到最前，作为默认/基线入口。
    if let Some(pos) = profiles.iter().position(|p| p == "web") {
        if pos != 0 {
            profiles.remove(pos);
            profiles.insert(0, "web".to_string());
        }
    }
    profiles
}

#[tauri::command]
pub(crate) fn list_profiles(app: AppHandle, state: State<'_, HarnessState>) -> Vec<String> {
    // dsh 的 home 是 ~/.dsh（Windows 上为 %USERPROFILE%\.dsh），DSH_HOME 优先。
    let dsh_home = if let Some(home) = env::var_os("DSH_HOME") {
        PathBuf::from(home)
    } else if let Some(home) = home_directory() {
        home.join(".dsh")
    } else {
        PathBuf::from(".dsh")
    };
    let profiles_dir = dsh_home.join("profiles");

    let mut profiles: Vec<String> = Vec::new();
    let mut found_dirs: Vec<String> = Vec::new();
    if let Ok(entries) = std::fs::read_dir(&profiles_dir) {
        for entry in entries.flatten() {
            if let Ok(file_type) = entry.file_type() {
                if file_type.is_dir() {
                    let name = entry.file_name().to_string_lossy().into_owned();
                    if name != "node_modules" {
                        found_dirs.push(name.clone());
                        profiles.push(name);
                    }
                }
            }
        }
    }

    // 诊断日志：帮助排查「为何只显示 web」——通常是 HOME/DSH_HOME 被沙箱/启动器重定向。
    emit_log(
        &app,
        &state.logs,
        "desk",
        format!(
            "list_profiles: DSH_HOME={:?}, HOME={:?}, USERPROFILE={:?}, dsh_home={:?}, profile_dir={:?}, found {} dir(s): {:?}",
            env::var_os("DSH_HOME"),
            env::var_os("HOME"),
            env::var_os("USERPROFILE"),
            dsh_home,
            profiles_dir,
            found_dirs.len(),
            found_dirs
        ),
    );

    if !profiles.iter().any(|p| p == "web") {
        profiles.push("web".to_string());
    }
    profiles.sort();
    if let Some(pos) = profiles.iter().position(|p| p == "web") {
        if pos != 0 {
            profiles.remove(pos);
            profiles.insert(0, "web".to_string());
        }
    }
    profiles
}

/// 设置当前要启动的 dsh profile（持久化在前端；后端仅存内存态，重启应用由前端重新下发）。
/// 仅接受 `list_profiles` 已知存在的 profile，拒绝启动不存在的 profile。
#[tauri::command]
pub(crate) fn set_active_profile(state: State<'_, HarnessState>, name: String) -> Result<(), String> {
    let name = name.trim().to_string();
    if name.is_empty() {
        return Err("profile 名称不能为空。".to_string());
    }
    if !list_profiles_inner().iter().any(|p| p == &name) {
        return Err(format!("profile「{name}」不存在。"));
    }
    let mut guard = state
        .active_profile
        .lock()
        .map_err(|_| "无法锁定 profile 状态。".to_string())?;
    *guard = name;
    Ok(())
}

/// 删除一个 dsh profile：移除 `$DSH_HOME/profiles/<name>` 整个目录（不可恢复）。
/// 护栏（防误删）：名称必须存在于已知 profile（`list_profiles_inner`，天然防路径穿越）、
/// 不能是基线 profile「web」、不能是当前选中的 profile（即 Harness 正在使用的那个）、
/// 删除后至少保留 1 个 profile。其余 profile 未被使用，即使 Harness 运行中也可安全删除，
/// 无需先停止。成功后返回被删目录的绝对路径（供前端提示）。
#[tauri::command]
pub(crate) fn delete_profile(state: State<'_, HarnessState>, name: String) -> Result<String, String> {
    let name = name.trim().to_string();
    if name.is_empty() {
        return Err("profile 名称不能为空。".to_string());
    }
    let profiles = list_profiles_inner();
    if !profiles.iter().any(|p| p == &name) {
        return Err(format!("profile「{name}」不存在。"));
    }
    if name == "web" {
        return Err("基线 profile「web」不可删除。".to_string());
    }
    // 不能删除当前选中的 profile（即 Harness 正在使用的那个）；其余 profile 未被使用，
    // 即使 Harness 运行中也可安全删除，无需先停止。
    {
        let guard = state
            .active_profile
            .lock()
            .map_err(|_| "无法锁定 profile 状态。".to_string())?;
        if *guard == name {
            return Err(format!("当前正在使用的 profile「{name}」不可删除，请先切换到其他 profile。"));
        }
    }
    // 至少保留 1 个 profile。
    if profiles.len() <= 1 {
        return Err("至少需要保留 1 个 profile。".to_string());
    }
    let dir = dsh_home_dir().join("profiles").join(&name);
    std::fs::remove_dir_all(&dir).map_err(|e| format!("删除 profile「{name}」失败：{e}"))?;
    Ok(dir.to_string_lossy().to_string())
}

/// dsh 数据根目录：DSH_HOME 优先，否则 ~/.dsh。
fn dsh_home_dir() -> PathBuf {
    if let Some(home) = env::var_os("DSH_HOME") {
        PathBuf::from(home)
    } else if let Some(home) = home_directory() {
        home.join(".dsh")
    } else {
        PathBuf::from(".dsh")
    }
}

/// A6 跨设备继续：本机配置备份目录（~/<User>/WallHarnessDesk/backups）。
fn backup_dir() -> Result<PathBuf, String> {
    let home = home_directory().ok_or("无法确定用户目录。")?;
    Ok(home.join("WallHarnessDesk").join("backups"))
}

/// A6 跨设备继续：把各 dsh profile 的配置文件（package.json / cordis.patch.yml）
/// 与应用偏好打包成 JSON，写入本机备份目录，返回写入的文件完整路径。
///
/// 注意：只导出「配置」层面（bundles / patch），不导 `node_modules`、`.dsh`
/// 运行时数据与 `pnpm-lock.yaml`；导入后需在新机器重新安装 profile 依赖以启用。
#[tauri::command]
/// A6 跨设备继续：把当前应用偏好收集并交给 Rust 导出到备份目录，结果以 toast 反馈。
pub(crate) fn export_config(app: AppHandle, prefs_json: String) -> Result<String, String> {
    // 应用偏好（前端传来的 localStorage 快照）；解析失败则用空对象，不影响 profile 导出。
    let app_prefs: serde_json::Value =
        serde_json::from_str(&prefs_json).unwrap_or(serde_json::Value::Object(Default::default()));
    let payload = build_config_payload(&app, &app_prefs)?;

    let backup_dir = backup_dir()?;
    std::fs::create_dir_all(&backup_dir).map_err(|e| format!("无法创建备份目录：{e}"))?;
    let now = chrono::Local::now();
    let file_name = format!(
        "wall-harness-desk-config-{}.json",
        now.format("%Y%m%d-%H%M%S")
    );
    let file_path = backup_dir.join(&file_name);
    let json = serde_json::to_string_pretty(&payload).map_err(|e| format!("序列化配置失败：{e}"))?;
    std::fs::write(&file_path, json).map_err(|e| format!("写入备份文件失败：{e}"))?;
    Ok(file_path.to_string_lossy().into_owned())
}

/// 收集待同步/备份的配置包：应用偏好 + 各 profile 文件 + 云端配置(CloudConfig)。
/// 供 `export_config` 与 C1 云端同步共用。
pub(crate) fn build_config_payload(
    app: &AppHandle,
    app_prefs: &serde_json::Value,
) -> Result<serde_json::Value, String> {
    let profiles_dir = dsh_home_dir().join("profiles");
    let mut profiles = serde_json::Map::new();
    for name in list_profiles_inner() {
        let profile_dir = profiles_dir.join(&name);
        let mut files = serde_json::Map::new();
        for rel in ["package.json", "cordis.patch.yml"] {
            if let Ok(content) = std::fs::read_to_string(profile_dir.join(rel)) {
                files.insert((*rel).to_string(), serde_json::Value::String(content));
            }
        }
        if !files.is_empty() {
            let mut entry = serde_json::Map::new();
            entry.insert("files".to_string(), serde_json::Value::Object(files));
            profiles.insert(name, serde_json::Value::Object(entry));
        }
    }

    let cloud = crate::cloud::load_cloud_config(app);
    let cloud_val = serde_json::to_value(&cloud).map_err(|e| format!("序列化云端配置失败：{e}"))?;

    let now = chrono::Local::now();
    Ok(serde_json::json!({
        "schema_version": 1,
        "app": "wall-harness-desk",
        "exported_at": now.to_rfc3339(),
        "app_prefs": app_prefs.clone(),
        "profiles": serde_json::Value::Object(profiles),
        "cloud_config": cloud_val,
    }))
}

/// A6 跨设备继续：返回备份目录的绝对路径，供前端在 UI 中明确展示，
/// 避免用户只看到相对的 `WallHarnessDesk/backups` 而找不到文件。
#[tauri::command]
pub(crate) fn backup_dir_path() -> Result<String, String> {
    Ok(backup_dir()?.to_string_lossy().into_owned())
}

/// A6 跨设备继续：列出备份目录中的配置备份文件（纯文件名），供前端选择导入。
#[tauri::command]
pub(crate) fn list_backups() -> Result<Vec<String>, String> {
    let backup_dir = backup_dir()?;
    let mut names: Vec<String> = Vec::new();
    if let Ok(entries) = std::fs::read_dir(&backup_dir) {
        for entry in entries.flatten() {
            if let Ok(ft) = entry.file_type() {
                if ft.is_file() {
                    let n = entry.file_name().to_string_lossy().into_owned();
                    if n.ends_with(".json") {
                        names.push(n);
                    }
                }
            }
        }
    }
    names.sort();
    Ok(names)
}

/// A6 跨设备继续：从备份文件恢复 profile 配置与应用偏好。
/// 仅接受纯文件名（防路径穿越）；profile 名称与配置文件名同样会被校验。
#[tauri::command]
pub(crate) fn import_config(file_name: String) -> Result<String, String> {
    if file_name.contains("..") || file_name.contains('/') || file_name.contains('\\') {
        return Err("非法的备份文件名。".to_string());
    }
    let path = backup_dir()?.join(&file_name);
    let content = std::fs::read_to_string(&path).map_err(|e| format!("读取备份文件失败：{e}"))?;
    let payload: serde_json::Value =
        serde_json::from_str(&content).map_err(|e| format!("解析备份文件失败：{e}"))?;
    let (prefs, profile_count) = restore_config_payload(&payload)?;
    serde_json::to_string(&serde_json::json!({
        "prefs": prefs,
        "profile_count": profile_count,
    }))
    .map_err(|e| format!("序列化偏好失败：{e}"))
}

/// 还原 profiles 文件并提取应用偏好；供 `import_config` 与 C1 云端同步下载共用。
pub(crate) fn restore_config_payload(
    payload: &serde_json::Value,
) -> Result<(serde_json::Value, usize), String> {
    if payload.get("app").and_then(|v| v.as_str()) != Some("wall-harness-desk") {
        return Err("该文件不是 Wall Harness Desk 的配置备份。".to_string());
    }
    if payload.get("schema_version").and_then(|v| v.as_u64()) != Some(1) {
        return Err("不支持的备份格式版本。".to_string());
    }

    let profiles_dir = dsh_home_dir().join("profiles");
    if let Some(profiles) = payload.get("profiles").and_then(|v| v.as_object()) {
        for (name, entry) in profiles {
            if name.contains("..") || name.contains('/') || name.contains('\\') {
                return Err(format!("非法的 profile 名称：{name}"));
            }
            let profile_dir = profiles_dir.join(name);
            std::fs::create_dir_all(&profile_dir)
                .map_err(|e| format!("创建 profile 目录失败：{e}"))?;
            if let Some(files) = entry.get("files").and_then(|v| v.as_object()) {
                for (rel, content) in files {
                    if rel.contains("..") || rel.contains('/') || rel.contains('\\') {
                        return Err(format!("非法的配置文件名：{rel}"));
                    }
                    if let Some(s) = content.as_str() {
                        std::fs::write(profile_dir.join(rel), s)
                            .map_err(|e| format!("写入 {rel} 失败：{e}"))?;
                    }
                }
            }
        }
    }

    let app_prefs = payload
        .get("app_prefs")
        .cloned()
        .unwrap_or(serde_json::Value::Object(Default::default()));
    let profile_count = payload
        .get("profiles")
        .and_then(|v| v.as_object())
        .map(|m| m.len())
        .unwrap_or(0);
    Ok((app_prefs, profile_count))
}

/// 读取某个 package.json 的 version 字段；文件缺失、JSON 损坏或版本为空都视为「未知版本」。
fn read_package_version(pkg_json: &std::path::Path) -> Option<String> {
    let content = fs::read_to_string(pkg_json).ok()?;
    let pkg: serde_json::Value = serde_json::from_str(&content).ok()?;
    let version = pkg.get("version")?.as_str()?.trim();
    (!version.is_empty()).then(|| version.to_string())
}

/// pnpm 在 Windows 上常把 `link:` 目标写成 MSYS 风格 `/c/foo`，直接交给系统 API
/// 会被解释成「当前盘根下的 c 目录」。这里还原成原生 `C:/foo`。
fn native_spec_path(raw: &str) -> PathBuf {
    let b = raw.as_bytes();
    if b.len() >= 3 && b[0] == b'/' && b[2] == b'/' && b[1].is_ascii_alphabetic() {
        let drive = (b[1] as char).to_ascii_uppercase();
        return PathBuf::from(format!("{drive}:/{}", &raw[3..]));
    }
    PathBuf::from(raw)
}

/// 解析依赖的**真实已安装版本**，而不是 `dependencies` 里的安装规格。
///
/// 规格可能是 `file:...pkg.tgz`、`link:/path`、`workspace:*`、`git+https://...`，
/// 这些都不是版本号（旧实现从规格串里抠数字，得到过 `..4.17.21.` 这种假版本）。
/// 优先级：profile 的 `node_modules/<pkg>/package.json` → `link:`/`file:` 指向的本地目录
/// → 规格本身是裸 semver。仍读不到时返回 null，由前端跳过该能力项。
fn resolve_installed_version(
    profile_dir: &std::path::Path,
    pkg_name: &str,
    spec: &str,
) -> Option<String> {
    let mut installed = profile_dir.join("node_modules");
    for seg in pkg_name.split('/') {
        installed.push(seg);
    }
    if let Some(v) = read_package_version(&installed.join("package.json")) {
        return Some(v);
    }
    if let Some((scheme, raw)) = spec.split_once(':') {
        if matches!(scheme, "link" | "file" | "workspace") {
            if let Some(v) = read_package_version(&native_spec_path(raw).join("package.json")) {
                return Some(v);
            }
        }
    }
    let bare = spec.trim();
    if !bare.is_empty()
        && bare.starts_with(|c: char| c.is_ascii_digit())
        && bare
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '+'))
    {
        return Some(bare.to_string());
    }
    None
}

/// 判断一个已安装包是否是「技能包」：其目录内（有限深度）存在 `SKILL.md`。
///
/// 市场安装的技能走 cordis bundle，会像普通插件一样进 profile 的 `dependencies`，
/// 仅凭依赖名无法区分；但技能包一定带 `SKILL.md`（样例包在 `<pkg>/<skill>/SKILL.md`）。
/// 由此把已安装项在 UI 上分到「插件 / 技能」两区，不依赖安装来源或本地记录。
/// 跳过 `node_modules` / `.git` / 隐藏目录，限制深度 3，避免误判和深递归开销。
fn package_contains_skill(dir: &std::path::Path) -> bool {
    fn walk(dir: &std::path::Path, depth: u32) -> bool {
        if depth > 3 {
            return false;
        }
        let Ok(entries) = fs::read_dir(dir) else {
            return false;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            let name = entry.file_name();
            let name = name.to_string_lossy();
            if name.starts_with('.') || name == "node_modules" {
                continue;
            }
            if path.is_file() {
                if name.eq_ignore_ascii_case("SKILL.md") {
                    return true;
                }
            } else if path.is_dir() && walk(&path, depth + 1) {
                return true;
            }
        }
        false
    }
    walk(dir, 0)
}

/// A7 插件管理：列出某个 profile 已安装的插件（来源是其 `package.json` 的 `dependencies`）。
///
/// dsh 的插件本质就是 profile 的依赖包，`dsh plugin --profile <name> add` 会把包装进
/// 这里的 `dependencies`。直接读它即可，无需启动 dsh。每项另带 `installedVersion`
/// （从已安装包读到的真实版本），供 C3 能力快照使用；`capType` 由包内是否含 SKILL.md
/// 判定，供「已安装」tab 把技能与插件分区展示。
#[tauri::command]
pub(crate) fn list_profile_plugins(name: String) -> Result<serde_json::Value, String> {
    let home = home_directory().unwrap_or_else(|| PathBuf::from("."));
    let dsh_home = env::var_os("DSH_HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|| home.join(".dsh"));
    let profile_dir = dsh_home.join("profiles").join(&name);
    let pkg_path = profile_dir.join("package.json");
    let content = std::fs::read_to_string(&pkg_path)
        .map_err(|e| format!("无法读取 profile「{name}」的 package.json：{e}"))?;
    let pkg: serde_json::Value = serde_json::from_str(&content)
        .map_err(|e| format!("解析 profile「{name}」的 package.json 失败：{e}"))?;
    let deps = pkg
        .get("dependencies")
        .and_then(|d| d.as_object())
        .cloned()
        .unwrap_or_default();
    let mut items: Vec<serde_json::Value> = Vec::new();
    for (pkg_name, version) in deps {
        let spec = version.as_str().unwrap_or("").to_string();
        let installed_version = resolve_installed_version(&profile_dir, &pkg_name, &spec);
        // 从磁盘真实状态判定类型：包目录内含 SKILL.md 即为技能，否则按插件。
        // 解析包目录与 resolve_installed_version 一致（node_modules/<pkg>，兼容 scope 包）。
        let mut pkg_dir = profile_dir.join("node_modules");
        for seg in pkg_name.split('/') {
            pkg_dir.push(seg);
        }
        // file:/link: 安装的版本解析可能落到 spec 指向的目录；技能检测同样兼容该情形。
        let skill_dir = if pkg_dir.is_dir() {
            Some(pkg_dir.clone())
        } else if let Some((scheme, raw)) = spec.split_once(':') {
            if matches!(scheme, "link" | "file" | "workspace") {
                Some(native_spec_path(raw))
            } else {
                None
            }
        } else {
            None
        };
        let cap_type = if skill_dir.as_deref().map(package_contains_skill).unwrap_or(false) {
            "SKILL"
        } else {
            "PLUGIN"
        };
        // @deepseek-ai/dsh-base 是 profile 的核心运行时，卸载会破坏整个 profile，禁止删除。
        let protected = pkg_name == "@deepseek-ai/dsh-base";
        items.push(serde_json::json!({
            "name": pkg_name,
            "version": spec,
            "installedVersion": installed_version,
            "protected": protected,
            "capType": cap_type,
        }));
    }
    items.sort_by(|a, b| a["name"].as_str().cmp(&b["name"].as_str()));
    Ok(serde_json::json!({ "profile": name, "plugins": items }))
}

/// C3 能力快照：列出当前生效上下文里已安装的 dsh 技能。
///
/// 目录约定来自 `@deepseek-ai/dsh-skill-filesystem` 的 user-dsh 根：`<dshHome>/skills`。
/// 一级目录里的 `<name>/SKILL.md` 与平铺的 `<name>.md` 各算一个技能（刻意不递归，
/// 与 dsh 的发现规则一致）。`SKILL.md` 的 YAML frontmatter 中 `name` 优先作为能力编码，
/// `version` 作为版本；能力项必须有版本，frontmatter 未声明 version 的技能返回 null，
/// 前端会跳过它而不是上传一条「无版本」能力。
/// 目录不存在是正常空状态，返回空数组而不是报错。
///
/// **工作台隔离**：工作台不是「profile 之上的一层无关上下文」——启用工作台时
/// 物化出的 patch 会把技能发现根指向工作台自有目录并关掉默认根
/// （`includeDefaultRoots: false`），dsh 实际只看得到工作台目录里的技能。
/// 因此传入 `workspace_code` 时按工作台目录读；工作台没配置技能（目录不存在）
/// 才回退全局根，与 patch 的实际行为一致。
///
/// 返回的 `source` 标明技能来自 `workspace` 还是 `global`，前端据此提示用户。
#[tauri::command]
pub(crate) fn list_installed_skills(workspace_code: Option<String>) -> Result<serde_json::Value, String> {
    let home = home_directory().unwrap_or_else(|| PathBuf::from("."));
    let dsh_home = env::var_os("DSH_HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|| home.join(".dsh"));
    let (root, source) = match workspace_code
        .as_deref()
        .and_then(crate::workspace::workspace_skills_root)
    {
        Some(dir) => (dir, "workspace"),
        None => (dsh_home.join("skills"), "global"),
    };
    let mut skills: Vec<serde_json::Value> = Vec::new();
    if let Ok(entries) = fs::read_dir(&root) {
        for entry in entries.flatten() {
            let path = entry.path();
            let (fallback_name, doc) = if path.is_dir() {
                let skill_md = path.join("SKILL.md");
                if !skill_md.is_file() {
                    continue;
                }
                (entry.file_name().to_string_lossy().into_owned(), skill_md)
            } else if path.extension().and_then(|e| e.to_str()) == Some("md") {
                let stem = path
                    .file_stem()
                    .map(|s| s.to_string_lossy().into_owned())
                    .unwrap_or_default();
                if stem.is_empty() || stem.eq_ignore_ascii_case("SKILL") {
                    continue;
                }
                (stem, path.clone())
            } else {
                continue;
            };
            let content = fs::read_to_string(&doc).unwrap_or_default();
            let (front_name, front_version) = parse_skill_frontmatter(&content);
            let name = front_name.unwrap_or(fallback_name);
            skills.push(serde_json::json!({
                "name": name,
                "version": front_version,
                "path": doc.to_string_lossy().to_string(),
            }));
        }
    }
    skills.sort_by(|a, b| a["name"].as_str().cmp(&b["name"].as_str()));
    Ok(serde_json::json!({
        "root": root.to_string_lossy().to_string(),
        "source": source,
        "skills": skills,
    }))
}

/// 解析 SKILL.md 开头的 YAML frontmatter，只取 `name` / `version` 两个标量。
/// frontmatter 是简单 `key: value` 行，去掉两侧引号即可；不为此引入 YAML 依赖。
fn parse_skill_frontmatter(content: &str) -> (Option<String>, Option<String>) {
    let mut lines = content.lines();
    if lines.next().map(str::trim) != Some("---") {
        return (None, None);
    }
    let mut name = None;
    let mut version = None;
    for line in lines {
        let line = line.trim();
        if line == "---" {
            break;
        }
        let (key, raw) = match line.split_once(':') {
            Some(pair) => pair,
            None => continue,
        };
        let value = raw.trim().trim_matches(|c| c == '\'' || c == '"').trim();
        if value.is_empty() {
            continue;
        }
        match key.trim() {
            "name" => name = Some(value.to_string()),
            "version" => version = Some(value.to_string()),
            _ => {}
        }
    }
    (name, version)
}

/// 上报安装/卸载事件到能力分析后端（best-effort：失败仅忽略，不影响主流程）。
///
/// 钩在真实生命周期事件上：[`import_recipe`] 每装成一个 bundle、`uninstall_plugin` 卸载成功时
/// 分别上报 install / uninstall。invoke 目前桌面侧无对应事件源（调用发生在 dsh 运行时内部，
/// 桌面不观测），故不在此伪造。
async fn report_install_event(app: &AppHandle, cap_code: &str, cap_kind: &str, install_action: i32, profile: &str) {
    let body = serde_json::json!({
        "capCode": cap_code,
        "capKind": cap_kind,
        "installAction": install_action,
        "installStatus": 1,
        // 安装/卸载发生在某个 dsh Profile 内，带上环境名；用户信息由
        // cloud_capability_upload 统一注入，无需这里重复处理。
        "profile": profile,
    });
    let _ = crate::cloud::cloud_capability_upload(
        app.clone(),
        "/api/v1/capability/upload/install".to_string(),
        body,
    )
    .await;
}

/// A7 插件管理：从某个 profile 卸载一个插件。
///
/// 机制与 `import_recipe` 对称——`import_recipe` 用 `dsh plugin --profile <name> add <pkg>`
/// 安装，这里用 `… remove <pkg>` 卸载（dsh 的 plugin 子命令会透传给 profile 内的 pnpm）。
/// 同样要透传 `DSH_HOME` 与 `PATH`（让 dsh 找到其内置 Node 与受控 pnpm），并用 spawn +
/// 独立线程读管道避免 `output()` 因缓冲区满而挂死。
#[tauri::command]
pub(crate) async fn uninstall_plugin(
    app: AppHandle,
    name: String,
    plugin: String,
) -> Result<(), String> {
    if plugin == "@deepseek-ai/dsh-base" {
        return Err("不能卸载核心运行时 @deepseek-ai/dsh-base，否则会破坏该 profile。".to_string());
    }
    let Some(command) = dsh_command(&app) else {
        return Err("未找到可用的 dsh 命令，请先确保 dsh 已安装并在 PATH 中。".to_string());
    };
    let home = home_directory().unwrap_or_else(|| PathBuf::from("."));
    let dsh_home = env::var_os("DSH_HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|| home.join(".dsh"));
    let profile_dir = dsh_home.join("profiles").join(&name);
    if !profile_dir.exists() {
        return Err(format!("Profile「{name}」不存在。"));
    }

    let node_options = env::var("NODE_OPTIONS")
        .map(|existing| format!("{existing} --max-old-space-size=1024"))
        .unwrap_or_else(|_| "--max-old-space-size=1024".to_string());
    let path_env = process_path(&command.program, &app);

    let mut child = hidden_command(&command.program);
    child
        .arg("plugin")
        .arg("--profile")
        .arg(&name)
        .arg("remove")
        .arg(&plugin)
        .current_dir(&home)
        .env("PATH", &path_env)
        .env("NODE_OPTIONS", &node_options)
        .env("DSH_HOME", &dsh_home)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    apply_no_window(&mut child);

    match child.spawn() {
        Ok(mut process) => {
            let mut stdout = process.stdout.take().expect("stdout piped");
            let mut stderr = process.stderr.take().expect("stderr piped");
            let stdout_handle = std::thread::spawn(move || {
                let mut buf = Vec::new();
                let _ = Read::read_to_end(&mut stdout, &mut buf);
                buf
            });
            let stderr_handle = std::thread::spawn(move || {
                let mut buf = Vec::new();
                let _ = Read::read_to_end(&mut stderr, &mut buf);
                buf
            });
            match process.wait() {
                Ok(status) => {
                    let stdout = String::from_utf8_lossy(&stdout_handle.join().unwrap_or_default())
                        .trim()
                        .to_string();
                    let stderr = String::from_utf8_lossy(&stderr_handle.join().unwrap_or_default())
                        .trim()
                        .to_string();
                    if status.success() {
                        report_install_event(&app, &plugin, "PLUGIN", 0, &name).await;
                        Ok(())
                    } else {
                        let combined = format!("{stdout} {stderr}").trim().to_string();
                        Err(if combined.is_empty() {
                            "卸载失败（无输出）".to_string()
                        } else {
                            combined
                        })
                    }
                }
                Err(error) => {
                    let _ = process.kill();
                    let _ = process.wait();
                    Err(format!("等待 dsh 进程结束失败：{error}"))
                }
            }
        }
        Err(error) => Err(format!("启动 dsh 失败：{error}")),
    }
}

/// A7 插件管理：向某个已存在的 profile 安装一个插件。
///
/// 与 `uninstall_plugin` 对称——`uninstall_plugin` 用 `… remove <pkg>` 卸载，这里用
/// `… add <spec>` 安装（dsh 的 plugin 子命令会透传给 profile 内的 pnpm）。安装成功后会
/// 经 `report_install_event` 上报 install 事件，供能力分析统计。
///
/// `spec` 是**真实的 pnpm 依赖规格**（如 `@scope/pkg`、`git+https://…#path:subdir`），
/// 不是能力码——能力码（如 `dsh-wall-notifier`）在 npm 上并不存在，直接拿去 add 必然 404。
/// 能力码由调用方另行传入，仅用于上报。
///
/// 注意：这里只往**已存在**的 profile 装（通常是当前 active profile），不会像
/// `import_recipe` 那样自动新建 profile；profile 不存在时直接报错，避免误建。
#[tauri::command]
pub(crate) async fn install_plugin(
    app: AppHandle,
    name: String,
    spec: String,
    cap_code: String,
) -> Result<InstallOutcome, String> {
    let Some(command) = dsh_command(&app) else {
        return Err("未找到可用的 dsh 命令，请先确保 dsh 已安装并在 PATH 中。".to_string());
    };
    let home = home_directory().unwrap_or_else(|| PathBuf::from("."));
    let dsh_home = env::var_os("DSH_HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|| home.join(".dsh"));
    let profile_dir = dsh_home.join("profiles").join(&name);
    if !profile_dir.exists() {
        return Err(format!("Profile「{name}」不存在，无法安装插件。"));
    }

    let node_options = env::var("NODE_OPTIONS")
        .map(|existing| format!("{existing} --max-old-space-size=1024"))
        .unwrap_or_else(|_| "--max-old-space-size=1024".to_string());
    let path_env = process_path(&command.program, &app);

    let mut child = hidden_command(&command.program);
    child
        .arg("plugin")
        .arg("--profile")
        .arg(&name)
        .arg("add")
        .arg(&spec)
        .current_dir(&home)
        .env("PATH", &path_env)
        .env("NODE_OPTIONS", &node_options)
        .env("DSH_HOME", &dsh_home)
        // pnpm v10+ 在无 TTY 时会阻塞等待交互确认（如「是否允许构建脚本」），
        // 导致安装永远不返回、UI 停在「安装中…」。CI=true 让它直接按默认策略
        // 执行或失败，不等待输入（与官方 dshmarket 的 spawnEnv 做法一致）。
        .env("CI", "true")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    apply_no_window(&mut child);

    match child.spawn() {
        Ok(mut process) => {
            let mut stdout = process.stdout.take().expect("stdout piped");
            let mut stderr = process.stderr.take().expect("stderr piped");
            let stdout_handle = std::thread::spawn(move || {
                let mut buf = Vec::new();
                let _ = Read::read_to_end(&mut stdout, &mut buf);
                buf
            });
            let stderr_handle = std::thread::spawn(move || {
                let mut buf = Vec::new();
                let _ = Read::read_to_end(&mut stderr, &mut buf);
                buf
            });

            // 轮询等待，给安装设一个上限：网络慢 / pnpm 卡住时不让 UI 无限期停在
            // 「安装中…」，而是明确失败并把原因带回前端。
            const INSTALL_TIMEOUT_SECS: u64 = 900;
            let deadline = Instant::now() + Duration::from_secs(INSTALL_TIMEOUT_SECS);
            let status = loop {
                match process.try_wait() {
                    Ok(Some(status)) => break Some(status),
                    Ok(None) => {
                        if Instant::now() >= deadline {
                            let _ = process.kill();
                            let _ = process.wait();
                            break None;
                        }
                        std::thread::sleep(Duration::from_millis(200));
                    }
                    Err(error) => {
                        let _ = process.kill();
                        let _ = process.wait();
                        return Err(format!("等待 dsh 进程结束失败：{error}"));
                    }
                }
            };

            let stdout = String::from_utf8_lossy(&stdout_handle.join().unwrap_or_default())
                .trim()
                .to_string();
            let stderr = String::from_utf8_lossy(&stderr_handle.join().unwrap_or_default())
                .trim()
                .to_string();

            let Some(status) = status else {
                return Ok(InstallOutcome::failure(format!(
                    "安装超时（超过 {INSTALL_TIMEOUT_SECS} 秒未完成），已中止。{}",
                    describe_install_failure(&stdout, &stderr, &name)
                )));
            };

            if status.success() {
                // 上报用能力码（不是包名），保持与能力分析口径一致。
                report_install_event(&app, &cap_code, "PLUGIN", 1, &name).await;
                Ok(InstallOutcome::success(spec))
            } else {
                Ok(InstallOutcome::failure(describe_install_failure(
                    &stdout, &stderr, &name,
                )))
            }
        }
        Err(error) => Err(format!("启动 dsh 失败：{error}")),
    }
}

/// 把一次失败安装的 stdout/stderr 变成一条**可行动**的中文原因。
///
/// dsh 新版 plugin manager 会把 pnpm 的完整诊断写到
/// `profiles/<name>/.plugin-manager/logs/operation-*/pnpm.log`，stderr 里只留
/// `diagnostics: <path>` 一行。若只读 stderr，版本不兼容这类关键结论会丢失，
/// 前端只能看到 dsh 对 git 源追加的 allowBuilds 泛化提示。这里把日志读回来
/// 一起解析。
fn describe_install_failure(stdout: &str, stderr: &str, profile: &str) -> String {
    let mut combined = format!("{stdout}\n{stderr}");
    if let Some(path) = diagnostics_path(&combined.lines().map(str::trim).collect::<Vec<_>>()) {
        // 只接受本机可读的普通路径，避免把任意输入当文件路径打开。
        if path.len() < 512 && !path.contains('\n') {
            if let Ok(text) = fs::read_to_string(&path) {
                combined.push('\n');
                combined.push_str(&text);
            }
        }
    }
    summarize_install_output(&combined, profile)
}

/// 从 pnpm/dsh 输出里提炼真正的失败原因。
///
/// 旧实现只认 `[ERR_` 开头或含 "error" 的行，否则取最后一行；而 dsh 对任何
/// 「git 源 + pnpm 失败」都会追加一句 allowBuilds 泛化提示作为最后一行，于是
/// 「插件版本不兼容、dsh 主动拒绝安装并回滚」被显示成「把 key 加到 allowBuilds」，
/// 完全误导。这里按「明确结论 > 底层错误 > 泛化提示」排序。
fn summarize_install_output(output: &str, profile: &str) -> String {
    let lines: Vec<&str> = output
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .filter(|line| !line.starts_with("Progress:"))
        .collect();

    // 1) dsh 主动拒绝安装（插件与运行时版本不兼容）是最明确的结论，优先展示。
    let rejection = lines
        .iter()
        .find(|line| line.contains("installation rejected"))
        .or_else(|| {
            lines.iter().find(|line| {
                line.contains("is incompatible with dsh") && !line.contains("warning:")
            })
        });
    if let Some(line) = rejection {
        return describe_version_rejection(line, &lines, profile);
    }

    // 2) pnpm / 系统级错误行。pnpm 的错误前缀不一定带方括号，EPERM / ENOENT
    //    也不含 "error" 字样，旧实现会整行漏掉。注意不能只匹配裸 "ERR_"：
    //    警告里的 UND_ERR_CONNECT_TIMEOUT 之类的字样会被误判成根因。
    let strong_markers = ["[ERR_", "[EPERM]", "[ENOENT]"];
    if let Some(line) = lines.iter().find(|line| {
        !line.starts_with("[WARN]")
            && (strong_markers.iter().any(|marker| line.contains(marker))
                || line.starts_with("ERR_")
                || line.contains("Ignored build scripts:")
                || line.contains("Command failed with exit code"))
    }) {
        return shorten(line, 320);
    }
    if let Some(line) = lines
        .iter()
        .find(|line| !line.starts_with("[WARN]") && line.contains("error") && line.len() > 8)
    {
        return shorten(line, 320);
    }

    // 3) 只剩 dsh 的 git/allowBuilds 泛化提示时，不能把它当根因展示。
    if lines.iter().any(|line| line.contains("allowBuilds in ")) {
        let diag = diagnostics_path(&lines)
            .map(|path| format!(" 完整日志：{path}"))
            .unwrap_or_default();
        return format!(
            "dsh 调用 pnpm 安装 git 源插件失败，但未给出明确原因（常见为构建脚本未在 profile 的 allowBuilds 放行，或依赖下载失败）。{diag}"
        );
    }

    // 4) 兜底：最后一行非空输出；输出为空时给明确文案。
    match lines.last() {
        Some(line) => shorten(line, 320),
        None => "安装失败（无输出）".to_string(),
    }
}

/// 把 dsh 的版本不兼容长文案（内含整段 peerDependencies JSON）压成可读者。
fn describe_version_rejection(line: &str, lines: &[&str], profile: &str) -> String {
    let plugin = line
        .split_once("Plugin ")
        .map(|(_, rest)| rest.split(" is incompatible").next().unwrap_or(rest))
        .unwrap_or("该插件");
    let runtime = line
        .split_once("is incompatible with dsh ")
        .map(|(_, rest)| rest.split(':').next().unwrap_or(rest))
        .unwrap_or("当前 dsh");
    let peer_note = line
        .split_once("peerDependencies ")
        .map(|(_, rest)| rest.split(". Running it").next().unwrap_or(rest))
        .map(|peers| format!("（peer 依赖要求 {}）", shorten(peers.trim(), 160)))
        .unwrap_or_default();
    let diag = diagnostics_path(lines)
        .map(|path| format!(" 完整日志：{path}"))
        .unwrap_or_default();
    let decision = if line.contains("installation rejected") {
        "dsh 已拒绝安装并回滚"
    } else {
        "检测到版本不兼容"
    };
    // dsh 的日志只写 `dsh plugin allow-version` 简写，实际用法必须带 profile、
    // 精确包版本、运行时版本和 --accept-risk，否则命令无法执行。这里按 dsh CLI
    // 的真实参数拼出可直接复制的完整命令。
    let exemption = if plugin != "该插件" && runtime != "当前 dsh" {
        format!(
            "若确认承担风险，可执行 `dsh plugin --profile {profile} allow-version {plugin} --dsh-version {runtime} --accept-risk` 后重试。"
        )
    } else {
        "若确认承担风险，请在 dsh 中对该精确版本授予豁免后重试。".to_string()
    };
    format!(
        "插件 {plugin} 与当前 dsh {runtime} 不兼容，{decision}{peer_note}。建议升级插件到兼容版本；{exemption}{diag}"
    )
}

/// 取 dsh 输出的 `diagnostics: <path>` 日志路径。
fn diagnostics_path(lines: &[&str]) -> Option<String> {
    lines.iter().find_map(|line| {
        line.split_once("diagnostics: ")
            .map(|(_, path)| path.trim().to_string())
    })
}

/// 按字符数截断，避免超长 peerDependencies JSON 把卡片撑爆（不切坏 UTF-8）。
fn shorten(text: &str, max: usize) -> String {
    let text = text.trim();
    if text.chars().count() <= max {
        return text.to_string();
    }
    let mut out: String = text.chars().take(max).collect();
    out.push('…');
    out
}


#[tauri::command]
pub(crate) async fn start_harness(
    app: AppHandle,
    state: State<'_, HarnessState>,
) -> Result<HarnessStatus, String> {
    // 用户主动启动：复位受控停止标记、崩溃计数与自动安全模式，使后续非预期退出
    // 可被自愈，并让本次启动使用用户手动设置的安全模式（而非崩溃自动触发的）。
    state.stop_requested.store(false, Ordering::Release);
    state.consecutive_crashes.store(0, Ordering::Release);
    state.safe_mode_auto.store(false, Ordering::Release);
    start_harness_inner(&app, &state).await
}


#[tauri::command]
pub(crate) async fn restart_harness(
    app: AppHandle,
    state: State<'_, HarnessState>,
) -> Result<HarnessStatus, String> {
    // 受控重启期间标记 stop_requested，避免自愈守护在 stop→start 的间隙误拉起。
    state.stop_requested.store(true, Ordering::Release);
    stop_harness_inner(&app, &state);
    state.stop_requested.store(false, Ordering::Release);
    state.consecutive_crashes.store(0, Ordering::Release);
    state.safe_mode_auto.store(false, Ordering::Release);
    start_harness_inner(&app, &state).await
}


#[tauri::command]
pub(crate) fn stop_harness(app: AppHandle, state: State<'_, HarnessState>) -> Result<HarnessStatus, String> {
    // 用户主动停止：标记后自愈守护会跳过自动重启。
    state.stop_requested.store(true, Ordering::Release);
    stop_harness_inner(&app, &state);
    Ok(snapshot(&state))
}


#[tauri::command]
pub(crate) fn harness_logs(state: State<'_, HarnessState>) -> Vec<HarnessLog> {
    state
        .logs
        .lock()
        .map(|logs| logs.iter().cloned().collect())
        .unwrap_or_default()
}


#[tauri::command]
pub(crate) fn clear_harness_logs(state: State<'_, HarnessState>) {
    if let Ok(mut logs) = state.logs.lock() {
        logs.clear();
    }
}


#[tauri::command]
pub(crate) fn set_memory_saver(state: State<'_, HarnessState>, enabled: bool) -> Result<(), String> {
    state.memory_saver.store(enabled, Ordering::Release);
    Ok(())
}


/// 导入一份「工作配方」：把配方声明的插件（bundles）落成一个 dsh profile。
///
/// 机制与 dsh 自身的提示一致——`dsh plugin --profile <name> add <pkg>` 会在 profile
/// 不存在时自动创建它（默认带 `@deepseek-ai/dsh-base`，再叠加配方声明的插件）。
/// 因此这里只需要循环对每个 bundle 执行一次 `add`，dsh 负责建 profile + 装包。
///
/// 若目标 profile 已存在，直接返回错误，避免把配方静默合并进既有 profile。
#[tauri::command]
pub(crate) async fn import_recipe(
    app: AppHandle,
    name: String,
    bundles: Vec<String>,
    // 配方码：仅用于把「版本不兼容」上报回管控端（工作台导入也走这里，传工作台码）。
    // 缺省时退回 profile 名，保证老版本前端不传也不会报参数错误。
    target_code: Option<String>,
) -> RecipeImportResult {
    let Some(command) = dsh_command(&app) else {
        return RecipeImportResult {
            profile: name,
            created: false,
            plugins: Vec::new(),
            error: Some(
                "未找到可用的 dsh 命令，请先确保 dsh 已安装并在 PATH 中。".to_string(),
            ),
        };
    };

    // 解析 dsh 的 home（与运行时一致：DSH_HOME 优先，否则 ~/.dsh），用于判断
    // profile 是否已存在，并把同一 DSH_HOME 透传给子进程，确保装到同一份数据。
    let home = home_directory().unwrap_or_else(|| PathBuf::from("."));
    let dsh_home = env::var_os("DSH_HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|| home.join(".dsh"));
    let profile_dir = dsh_home.join("profiles").join(&name);
    if profile_dir.exists() {
        return RecipeImportResult {
            profile: name.clone(),
            created: false,
            plugins: Vec::new(),
            error: Some(format!(
                "Profile「{name}」已存在，导入会与之合并；请换个名字，或先在 dsh 中删除该 profile。"
            )),
        };
    }

    // dsh 自动生成的新 profile 的 pnpm-workspace.yaml 会把 allowBuilds 写成占位符
    // "set this to true or false"，导致 pnpm 11 跳过原生构建脚本（node-pty/koffi 等）
    // 并报 ERR_PNPM_IGNORED_BUILDS、退出码非 0。因此这里先显式写好 pnpm-workspace.yaml
    // （原生包 allowBuilds: true），dsh 会沿用而不覆写成占位符，安装即可成功。
    if let Err(err) = create_recipe_profile(&profile_dir, &name) {
        return RecipeImportResult {
            profile: name.clone(),
            created: false,
            plugins: Vec::new(),
            error: Some(format!("创建 profile 目录失败：{err}")),
        };
    }

    let node_options = env::var("NODE_OPTIONS")
        .map(|existing| format!("{existing} --max-old-space-size=1024"))
        .unwrap_or_else(|_| "--max-old-space-size=1024".to_string());
    let path_env = process_path(&command.program, &app);

    let mut plugins: Vec<PluginInstallStatus> = Vec::new();
    // 失败时的原始输出，用于识别「dsh 版本不兼容」并回传管控端。
    let mut raw_failures: Vec<String> = Vec::new();
    let report_target = target_code
        .as_deref()
        .map(str::trim)
        .filter(|code| !code.is_empty())
        .unwrap_or(&name)
        .to_string();
    for (index, bundle) in bundles.iter().enumerate() {
        // 单次 add 抽成 `run_plugin_add`，便于「allowBuilds 被写成占位符」时
        // 自愈（改写为 true）后在同一轮导入里重试一次，而不是直接判失败。
        let mut result = run_plugin_add(
            &command.program,
            &name,
            bundle,
            &home,
            &path_env,
            &node_options,
            &dsh_home,
        );
        if !result.0 && repair_allow_builds(&profile_dir) {
            result = run_plugin_add(
                &command.program,
                &name,
                bundle,
                &home,
                &path_env,
                &node_options,
                &dsh_home,
            );
        }
        let (ok, message, raw) = result;
        if ok {
            report_install_event(&app, bundle, "PLUGIN", 1, &name).await;
        } else {
            raw_failures.push(raw);
        }
        plugins.push(PluginInstallStatus {
            name: bundle.clone(),
            ok,
            message,
        });
        // 每装完一个插件就广播进度事件，前端可逐条显示，而不是等全部完成才出结果。
        let _ = app.emit(
            "recipe-import-progress",
            serde_json::json!({
                "profile": &name,
                "index": index,
                "total": bundles.len(),
                "plugin": &plugins[plugins.len() - 1],
            }),
        );
    }

    let created = profile_dir.exists();
    let any_failed = plugins.iter().any(|plugin| !plugin.ok);
    if !raw_failures.is_empty() {
        // 只上报，不改任何配置：管控端生成建议改法，管理员批准后才生效。
        crate::compat::report_install_compat(&app, "RECIPE", &report_target, &name, &raw_failures.join("\n")).await;
    }
    let error = if any_failed {
        Some("部分插件安装失败，详见结果列表。".to_string())
    } else {
        None
    };
    RecipeImportResult {
        profile: name,
        created,
        plugins,
        error,
    }
}

/// 修掉 `pnpm-workspace.yaml` 里 `allowBuilds` 的占位符。
///
/// dsh 初始化 profile 时可能写出 `allowBuilds: <包>: set this to true or false`（pnpm 11
/// 的脚手架文案）。此时 pnpm 会跳过原生包构建脚本并报 `ERR_PNPM_IGNORED_BUILDS`、
/// 退出码 1，配方导入被判失败。把占位符改成 `true` 是安全的——清单里只会列出确实需要
/// 跑构建脚本的包。返回是否真的改动过文件（调用方据此决定是否值得重试一次 add）。
fn repair_allow_builds(profile_dir: &Path) -> bool {
    let path = profile_dir.join("pnpm-workspace.yaml");
    let Ok(text) = fs::read_to_string(&path) else {
        return false;
    };
    if !text.contains("set this to true or false") {
        return false;
    }
    fs::write(&path, text.replace("set this to true or false", "true")).is_ok()
}

/// 跑一次 `dsh plugin --profile <name> add <bundle>`，返回（是否成功，失败原因）。
///
/// 两个关键点：用 spawn + 独立线程并发读 stdout/stderr，避免管道缓冲区写满导致
/// 子进程挂起（原生包构建日志量很大）；并设 600 秒上限，pnpm 卡死时不让前端
/// 无限期停在「安装中…」。`CI=true` 让 pnpm 不等交互确认。
fn run_plugin_add(
    program: &Path,
    name: &str,
    bundle: &str,
    home: &Path,
    path_env: &str,
    node_options: &str,
    dsh_home: &Path,
) -> (bool, String, String) {
    let mut child = hidden_command(program);
    child
        .arg("plugin")
        .arg("--profile")
        .arg(name)
        .arg("add")
        .arg(bundle)
        .current_dir(home)
        .env("PATH", path_env)
        .env("NODE_OPTIONS", node_options)
        .env("DSH_HOME", dsh_home)
        .env("CI", "true")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    apply_no_window(&mut child);

    const IMPORT_TIMEOUT_SECS: u64 = 900;
    let Ok(mut process) = child.spawn() else {
        return (false, "启动 dsh 失败".to_string(), "启动 dsh 失败".to_string());
    };
    let mut stdout = process.stdout.take().expect("stdout piped");
    let mut stderr = process.stderr.take().expect("stderr piped");
    let stdout_handle = std::thread::spawn(move || {
        let mut buf = Vec::new();
        let _ = Read::read_to_end(&mut stdout, &mut buf);
        buf
    });
    let stderr_handle = std::thread::spawn(move || {
        let mut buf = Vec::new();
        let _ = Read::read_to_end(&mut stderr, &mut buf);
        buf
    });

    let deadline = Instant::now() + Duration::from_secs(IMPORT_TIMEOUT_SECS);
    let wait_result = loop {
        match process.try_wait() {
            Ok(Some(status)) => break Ok(status),
            Ok(None) => {
                if Instant::now() >= deadline {
                    let _ = process.kill();
                    let _ = process.wait();
                    break Err(format!(
                        "安装超时（超过 {IMPORT_TIMEOUT_SECS} 秒未完成），已中止。"
                    ));
                }
                std::thread::sleep(Duration::from_millis(200));
            }
            Err(error) => {
                let _ = process.kill();
                let _ = process.wait();
                break Err(format!("等待 dsh 进程结束失败：{error}"));
            }
        }
    };

    let stdout = String::from_utf8_lossy(&stdout_handle.join().unwrap_or_default())
        .trim()
        .to_string();
    let stderr = String::from_utf8_lossy(&stderr_handle.join().unwrap_or_default())
        .trim()
        .to_string();

    match wait_result {
        Ok(status) if status.success() => (
            true,
            if stdout.is_empty() {
                "已安装".to_string()
            } else {
                stdout
            },
            String::new(),
        ),
        Ok(_) => (
            false,
            describe_install_failure(&stdout, &stderr, name),
            // 第三项是未加工的原始输出：失败原因会被压成一句中文，而「dsh 拒绝安装」
            // 需要原始行里的插件名与运行时版本才能上报给管控端。
            format!("{stdout}\n{stderr}"),
        ),
        Err(error) => {
            let combined = format!("{stdout} {stderr} {error}").trim().to_string();
            (
                false,
                if combined.is_empty() {
                    "等待 dsh 进程结束失败".to_string()
                } else {
                    combined.clone()
                },
                combined,
            )
        }
    }
}

/// 为导入的配方预创建 profile 目录，并写入正确的 `package.json` 与 `pnpm-workspace.yaml`。
///
/// 关键点：`pnpm-workspace.yaml` 的 `allowBuilds` 必须为 `true`（不能是 dsh 自动生成的
/// 占位符 `"set this to true or false"`）。否则 pnpm 11 会跳过原生构建脚本
/// （node-pty/koffi 等），导致 `dsh plugin add` 退出码非 0、导入被误判失败。
/// 预写好之后 dsh 会沿用、不再覆写成占位符。
fn create_recipe_profile(profile_dir: &Path, name: &str) -> Result<(), String> {
    fs::create_dir_all(profile_dir).map_err(|e| e.to_string())?;
    let package_json = serde_json::json!({
        "name": name,
        "version": "1.0.0",
        "private": true,
        "dsh": { "profile": { "bundles": [] } }
    });
    fs::write(
        profile_dir.join("package.json"),
        serde_json::to_string_pretty(&package_json).map_err(|e| e.to_string())?,
    )
    .map_err(|e| e.to_string())?;
    let workspace_yaml = "\
packages:\n  - .\n\nnodeLinker: hoisted\nautoInstallPeers: false\nallowBuilds:\n  '@deepseek-ai/dsh-subprocess-local': true\n  '@google/genai': true\n  cloudflared: true\n  cpu-features: true\n  koffi: true\n  node-pty: true\n  protobufjs: true\n  ssh2: true\n";
    fs::write(profile_dir.join("pnpm-workspace.yaml"), workspace_yaml)
        .map_err(|e| e.to_string())?;
    Ok(())
}

#[cfg(test)]
mod install_error_tests {
    use super::*;

    /// 复刻 2026-11-06 用户点击「客户端信息上报」安装失败时的真实输出：
    /// dsh 因 peer 版本不兼容拒绝安装并回滚，末尾却追加了 allowBuilds 泛化提示。
    const REJECTION_OUTPUT: &str = "\
dsh: warning: Plugin @nanmicoder/dsh-agent-teams@0.1.21 is incompatible with dsh 0.2.0-rc.2: peerDependencies {}.
dsh: installation rejected: Plugin dsh-client-info@0.1.0 is incompatible with dsh 0.2.0-rc.2: peerDependencies {\"@deepseek-ai/dsh-settings\":\"^0.1.0-rc.6\"}. Running it may cause crashes or data loss. Update the plugin or install a plugin version compatible with this dsh runtime.
dsh: restored package.json, pnpm-lock.yaml, and node_modules.
dsh: plugin command failed; diagnostics: C:/definitely-missing-operation/pnpm.log
dsh: git-hosted plugins build on install via their prepare script, which pnpm blocks until allowed — add the exact key pnpm printed above under allowBuilds in C:/Users/walls/.dsh/profiles/web/pnpm-workspace.yaml, then re-run";

    #[test]
    fn version_rejection_is_reported_instead_of_allowbuilds_hint() {
        let msg = describe_install_failure("", REJECTION_OUTPUT, "web");
        assert!(msg.contains("dsh-client-info@0.1.0"), "应指出具体插件：{msg}");
        assert!(msg.contains("0.2.0-rc.2"), "应指出运行时版本：{msg}");
        assert!(msg.contains("拒绝安装并回滚"), "应说明 dsh 主动拒绝：{msg}");
        assert!(msg.contains("@deepseek-ai/dsh-settings"), "应保留 peer 依赖线索：{msg}");
        assert!(!msg.contains("git-hosted plugins build"), "不能再显示泛化英文提示：{msg}");
        assert!(
            msg.contains(
                "dsh plugin --profile web allow-version dsh-client-info@0.1.0 --dsh-version 0.2.0-rc.2 --accept-risk"
            ),
            "应给出可直接复制的完整豁免命令：{msg}"
        );
    }

    /// 真实场景：stderr 只有泛化提示 + diagnostics 路径，根因写在日志文件里。
    #[test]
    fn diagnostics_log_is_read_back() {
        let path = std::env::temp_dir().join("dsh-install-rejection-probe.log");
        fs::write(
            &path,
            "dsh: installation rejected: Plugin dsh-client-info@0.1.0 is incompatible with dsh 0.2.0-rc.2: peerDependencies {\"@deepseek-ai/dsh-settings\":\"^0.1.0-rc.6\"}.\n",
        )
        .expect("write probe log");
        let stderr = format!(
            "dsh: plugin command failed; diagnostics: {}\ndsh: git-hosted plugins build on install, add the key under allowBuilds in C:/Users/walls/.dsh/profiles/web/pnpm-workspace.yaml",
            path.to_string_lossy()
        );
        let msg = describe_install_failure("", &stderr, "web");
        let _ = fs::remove_file(&path);
        assert!(msg.contains("dsh-client-info@0.1.0"), "应从日志里读回真实原因：{msg}");
        assert!(!msg.contains("git-hosted plugins build"), "不应照搬泛化提示：{msg}");
    }

    #[test]
    fn pnpm_error_line_wins_over_warning() {
        let output = "\
[WARN] GET https://registry.npmjs.org/@deepseek-ai%2Fschemastery error (UND_ERR_CONNECT_TIMEOUT).
[ERR_PNPM_META_FETCH_FAIL] GET https://registry.npmjs.org/@deepseek-ai%2Fschemastery: fetch failed";
        let msg = describe_install_failure(output, "", "web");
        assert!(msg.contains("ERR_PNPM_META_FETCH_FAIL"), "应选真正的错误行：{msg}");
    }

    #[test]
    fn eperm_line_is_not_dropped() {
        let msg = describe_install_failure(
            "[EPERM] EPERM: operation not permitted, unlink 'C:/Users/walls/.pnpm/store/v11/projects/abc'",
            "",
            "web",
        );
        assert!(msg.contains("EPERM"), "系统级错误也应展示：{msg}");
    }

    #[test]
    fn bare_allowbuilds_hint_is_downgraded() {
        let output = "\
dsh: pnpm failed in profile directory C:/Users/walls/.dsh/profiles/web
dsh: git-hosted plugins build on install via their prepare script, which pnpm blocks until allowed — add the exact key pnpm printed above under allowBuilds in C:/Users/walls/.dsh/profiles/web/pnpm-workspace.yaml, then re-run";
        let msg = describe_install_failure("", output, "web");
        assert!(msg.contains("未给出明确原因"), "泛化提示不能冒充根因：{msg}");
        assert!(!msg.contains("add the exact key"), "不应照搬英文提示：{msg}");
    }

    #[test]
    fn empty_output_has_fallback() {
        assert_eq!(summarize_install_output("", "web"), "安装失败（无输出）");
    }

    #[test]
    fn shorten_keeps_utf8_intact() {
        let text = "插件安装失败".repeat(200);
        assert!(shorten(&text, 20).ends_with('…'));
        assert_eq!(shorten(&text, 20).chars().count(), 21);
    }
}

#[cfg(test)]
mod skill_snapshot_tests {
    use super::*;

    #[test]
    fn frontmatter_name_and_version_are_read() {
        let md = "---\nname: excel-report\ndescription: 生成报表\nversion: '1.2.3'\n---\n\n# Excel\n";
        let (name, version) = parse_skill_frontmatter(md);
        assert_eq!(name.as_deref(), Some("excel-report"));
        assert_eq!(version.as_deref(), Some("1.2.3"));
    }

    #[test]
    fn missing_or_empty_frontmatter_is_tolerated() {
        assert_eq!(parse_skill_frontmatter("# 没有 frontmatter\n"), (None, None));
        assert_eq!(parse_skill_frontmatter("---\nname: \n---\n"), (None, None));
    }

    #[test]
    fn keys_after_frontmatter_are_ignored() {
        let md = "---\nname: demo\n---\nversion: 9.9.9\n";
        let (name, version) = parse_skill_frontmatter(md);
        assert_eq!(name.as_deref(), Some("demo"));
        assert_eq!(version, None);
    }
}

#[cfg(test)]
mod installed_version_tests {
    use super::*;

    fn temp_profile(tag: &str) -> PathBuf {
        let base = std::env::temp_dir().join(format!(
            "dsh-installed-version-{tag}-{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&base);
        fs::create_dir_all(&base).unwrap();
        base
    }

    #[test]
    fn msys_link_path_becomes_native_windows_path() {
        assert_eq!(native_spec_path("/c/work/pkg"), PathBuf::from("C:/work/pkg"));
        assert_eq!(native_spec_path("C:/work/pkg"), PathBuf::from("C:/work/pkg"));
        assert_eq!(native_spec_path("/usr/local"), PathBuf::from("/usr/local"));
    }

    #[test]
    fn node_modules_package_json_wins_over_tarball_spec() {
        let base = temp_profile("node-modules");
        let dir = base.join("node_modules").join("lodash");
        fs::create_dir_all(&dir).unwrap();
        fs::write(
            dir.join("package.json"),
            r#"{"name":"lodash","version":"4.17.21"}"#,
        )
        .unwrap();
        let v = resolve_installed_version(
            &base,
            "lodash",
            "file:C:/Users/walls/plugin_cache/lodash-4.17.21.tgz",
        );
        assert_eq!(v.as_deref(), Some("4.17.21"));
        fs::remove_dir_all(&base).ok();
    }

    #[test]
    fn link_target_package_json_is_used() {
        let base = temp_profile("link");
        let target = base.join("dsh-wall-mcp-manager");
        fs::create_dir_all(&target).unwrap();
        fs::write(
            target.join("package.json"),
            r#"{"name":"@sduwall/dsh-wall-mcp-manager","version":"0.2.1"}"#,
        )
        .unwrap();
        let spec = format!("link:{}", target.to_string_lossy());
        let v = resolve_installed_version(&base, "@sduwall/dsh-wall-mcp-manager", &spec);
        assert_eq!(v.as_deref(), Some("0.2.1"));
        fs::remove_dir_all(&base).ok();
    }

    #[test]
    fn non_version_specs_stay_unknown() {
        let base = temp_profile("unknown");
        assert_eq!(
            resolve_installed_version(&base, "@scope/x", "git+https://github.com/sduwall/x.git"),
            None
        );
        assert_eq!(
            resolve_installed_version(&base, "@scope/x", "workspace:*"),
            None
        );
        // 带范围前缀的规格不是「已安装版本」，读不到包时不能冒充版本。
        assert_eq!(
            resolve_installed_version(&base, "@scope/x", "^0.1.21"),
            None
        );
        assert_eq!(
            resolve_installed_version(&base, "@scope/x", "0.2.0-rc.2").as_deref(),
            Some("0.2.0-rc.2")
        );
        fs::remove_dir_all(&base).ok();
    }
}

#[cfg(test)]
mod supervisor_tests {
    use super::is_controlled_exit;

    #[test]
    fn profile_switch_with_cleared_stop_flag_is_controlled() {
        // restart_harness 在 stop→start 间隙就把 stop_requested 清成 false，
        // 但旧进程是被 stop_harness_inner 按 PID 标记杀掉的，不能算异常退出。
        assert!(is_controlled_exit(4242, 4242, false));
    }

    #[test]
    fn genuine_crash_after_restart_is_still_counted() {
        assert!(!is_controlled_exit(4343, 4242, false));
    }

    #[test]
    fn stop_flag_or_unknown_pid() {
        assert!(is_controlled_exit(4343, 4242, true));
        assert!(!is_controlled_exit(0, 0, false));
    }
}

