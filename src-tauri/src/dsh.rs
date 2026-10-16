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
    let mut probe = Command::new(&command.program);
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
    dsh_candidates(Some(app))
        .into_iter()
        .find(|candidate| is_executable(candidate))
        .map(|program| DshCommand { program })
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
    let mut probe = Command::new(program);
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
    // dsh used the positional `web` profile in older releases, while newer
    // releases use the canonical `--profile web` form. Recognize both shapes
    // so orphan cleanup keeps working across an in-place dsh update.
    let executable = executable_path.to_string_lossy();
    let legacy_marker = format!("{executable} web --port ");
    let profile_marker = format!("{executable} --profile web --port ");
    let (marker, marker_start) = if let Some(start) = command.find(&profile_marker) {
        (profile_marker.as_str(), start)
    } else if let Some(start) = command.find(&legacy_marker) {
        (legacy_marker.as_str(), start)
    } else {
        return false;
    };
    if marker_start > 0
        && command[..marker_start]
            .chars()
            .last()
            .is_some_and(|character| !character.is_whitespace())
    {
        return false;
    }

    let arguments = &command[marker_start + marker.len()..];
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
    let Ok(out) = Command::new("powershell")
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
    let Ok(out) = Command::new("/bin/ps")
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
    Command::new("tasklist")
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
    Command::new("/bin/kill")
        .args(["-0", &pid.to_string()])
        .status()
        .map(|status| status.success())
        .unwrap_or(false)
}


// Windows has no graceful TERM signal; taskkill /T /F atomically tears down
// the target process and all of its descendants in a single call.
#[cfg(target_os = "windows")]
pub(crate) fn terminate_dsh_web_process(pid: u32) {
    let _ = Command::new("taskkill")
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
        let _ = Command::new("/bin/kill")
            .args(["-TERM", &descendant.to_string()])
            .status();
    }
    let _ = Command::new("/bin/kill")
        .args(["-TERM", &pid.to_string()])
        .status();

    let deadline = Instant::now() + Duration::from_secs(2);
    while process_is_alive(pid) && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(100));
    }
    if process_is_alive(pid) {
        for descendant in &descendants {
            let _ = Command::new("/bin/kill")
                .args(["-KILL", &descendant.to_string()])
                .status();
        }
        let _ = Command::new("/bin/kill")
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
    port: u16,
    no_open_supported: bool,
    port_patch: Option<&Path>,
    profile: &str,
) -> Vec<String> {
    // 注意：--port 在 --profile web 模式下不控制 webserver 端口，但保留它
    // 一是兼容老版本假设，二是孤儿进程识别（is_managed_harness_command）
    // 依赖 `--profile web --port <port>` 命令行标记。
    let mut arguments = Vec::new();
    // --patch 是 dsh 顶层的未知透传 option，commander 在遇到位置参数
    // （`web`）后就不再解析后续 option，因此必须放在 --profile 之前，
    // 否则会被透传给 web app 报 “unknown option '--patch'” 并退出。
    if let Some(patch) = port_patch {
        arguments.push("--patch".to_string());
        arguments.push(patch.to_string_lossy().into_owned());
    }
    arguments.extend([
        "--profile".to_string(),
        profile.to_string(),
        "--port".to_string(),
        port.to_string(),
    ]);
    if no_open_supported {
        arguments.push("--no-open".to_string());
    }
    arguments
}


pub(crate) fn spawn_dsh(
    command: &DshCommand,
    port: u16,
    port_patch: Option<&Path>,
    profile: &str,
    app: &AppHandle,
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
        let mut process = Command::new(&node);
        process.arg(&bin_js);
        process
    } else {
        Command::new(&command.program)
    };

    // Cap the Harness backend's V8 heap so a long-lived session cannot balloon
    // to multiple GB of memory. 1 GB is ~5x the current steady-state usage.
    let node_options = env::var("NODE_OPTIONS")
        .map(|existing| format!("{existing} --max-old-space-size=1024"))
        .unwrap_or_else(|_| "--max-old-space-size=1024".to_string());

    let no_open_supported = dsh_supports_no_open_for_command(command, app);
    let arguments = dsh_web_arguments(port, no_open_supported, port_patch, profile);
    process
        .args(&arguments)
        .current_dir(home_directory().unwrap_or_else(|| PathBuf::from(".")))
        .env("PATH", process_path(&command.program, app))
        .env("NODE_OPTIONS", node_options)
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
    let result = Command::new("open").arg(url).status();
    #[cfg(target_os = "windows")]
    let result = {
        let mut open_cmd = Command::new("cmd");
        open_cmd.args(["/C", "start", "", url]);
        apply_no_window(&mut open_cmd);
        open_cmd.status()
    };
    #[cfg(target_os = "linux")]
    let result = Command::new("xdg-open").arg(url).status();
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

/// stdout 专用读取器：行为与 `spawn_output_reader` 一致，但额外从
/// `dsh web:` 行捕获 launch token 写入 `web_token`，并把首屏 URL 重写为
/// 带 token 的形式落到日志（便于排查）。token 只在首次出现时捕获一次。
pub(crate) fn spawn_stdout_token_reader<R>(
    reader: R,
    app: AppHandle,
    state: HarnessState,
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
                    if let Some(token) = extract_announced_web_token(&message) {
                        if let Ok(mut guard) = state.web_token.lock() {
                            if guard.is_none() {
                                *guard = Some(token);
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
                        emit_log(&app, &logs, stream, message);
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
            stopped_pid = Some(child.id());
            #[cfg(windows)]
            {
                let mut kill = Command::new("taskkill");
                kill.args(["/PID", &child.id().to_string(), "/T", "/F"]);
                apply_no_window(&mut kill);
                let _ = kill.status();
            }
            #[cfg(unix)]
            {
                let _ = Command::new("/bin/kill")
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
        let message = "未找到 dsh 可执行文件。请先点击“安装并启动”，或设置 DSH_BIN 环境变量。";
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
    // 绕过自定义/实验性 profile，便于插件或配置损坏时恢复。A3 多 Profile 上线后，
    // 非安全态将改用用户所选 profile。
    let safe = state.safe_mode.load(Ordering::Acquire) || state.safe_mode_auto.load(Ordering::Acquire);
    let profile = "web";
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

    let mut child = spawn_dsh(&command, port, port_patch.as_deref(), profile, app).map_err(|error| {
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
        spawn_stdout_token_reader(stdout, app.clone(), state.clone());
    }
    if let Some(stderr) = stderr {
        spawn_output_reader(stderr, app.clone(), state.logs.clone(), "stderr");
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
    let mut last_detail_log = Instant::now() - Duration::from_secs(10);

    loop {
        if !snapshot(state).running {
            let message = "dsh 启动后立即退出，请查看日志获取详细信息。".to_string();
            set_last_error(state, Some(message.clone()));
            emit_log(app, &state.logs, "desk", &message);
            return Err(message);
        }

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
            return Ok(snapshot(state));
        }

        // 每 ~5s 记录一次探活明细，便于定位「活而不就绪」的根因。
        if Instant::now().duration_since(last_detail_log) >= Duration::from_secs(5) {
            emit_log(app, &state.logs, "desk", format!("dsh 探活中（{detail}）"));
            last_detail_log = Instant::now();
        }

        if Instant::now() >= deadline {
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
pub(crate) fn spawn_crash_supervisor(app: AppHandle, state: HarnessState) {
    tauri::async_runtime::spawn(async move {
        loop {
            // 没有活跃子进程时轻量轮询，避免空转占用。
            if !snapshot(&state).running {
                tokio::time::sleep(Duration::from_secs(1)).await;
                continue;
            }
            // 子进程存活中：轮询等待其退出（不持锁，避免阻塞启动 / 停止路径）。
            while snapshot(&state).running {
                tokio::time::sleep(Duration::from_millis(500)).await;
            }
            // 用户主动停止或受控维护（更新 / 探活超时）期间的退出：不自愈。
            if state.stop_requested.load(Ordering::Acquire) {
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
            let _ = start_harness_inner(&app, &state).await;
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
    let result = Command::new("open").arg(path).status();
    #[cfg(target_os = "windows")]
    let result = Command::new("explorer.exe").arg(path).status();
    #[cfg(target_os = "linux")]
    let result = Command::new("xdg-open").arg(path).status();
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
    for (index, bundle) in bundles.iter().enumerate() {
        let mut child = Command::new(&command.program);
        child
            .arg("plugin")
            .arg("--profile")
            .arg(&name)
            .arg("add")
            .arg(bundle)
            .current_dir(&home)
            .env("PATH", &path_env)
            .env("NODE_OPTIONS", &node_options)
            .env("DSH_HOME", &dsh_home)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        apply_no_window(&mut child);
        // 用 spawn + 独立线程并发读 stdout/stderr，避免 `output()` 因管道缓冲区
        // 满而阻塞：dsh plugin add 编译 node-pty/koffi 等原生包时会输出大量
        // 构建日志，超过 Windows 管道缓冲区（约 8KB）后子进程被挂起，前端就会
        // 一直显示「安装中」。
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

                let (ok, message) = match process.wait() {
                    Ok(status) => {
                        let stdout_bytes = stdout_handle.join().unwrap_or_default();
                        let stderr_bytes = stderr_handle.join().unwrap_or_default();
                        let stdout = String::from_utf8_lossy(&stdout_bytes).trim().to_string();
                        let stderr = String::from_utf8_lossy(&stderr_bytes).trim().to_string();
                        let ok = status.success();
                        let message = if ok {
                            if stdout.is_empty() {
                                "已安装".to_string()
                            } else {
                                stdout
                            }
                        } else {
                            let combined = format!("{stdout} {stderr}").trim().to_string();
                            if combined.is_empty() {
                                "安装失败（无输出）".to_string()
                            } else {
                                combined
                            }
                        };
                        (ok, message)
                    }
                    Err(error) => {
                        let _ = process.kill();
                        let _ = process.wait();
                        let stdout_bytes = stdout_handle.join().unwrap_or_default();
                        let stderr_bytes = stderr_handle.join().unwrap_or_default();
                        let stdout = String::from_utf8_lossy(&stdout_bytes).trim().to_string();
                        let stderr = String::from_utf8_lossy(&stderr_bytes).trim().to_string();
                        let combined = format!("{stdout} {stderr} {error}").trim().to_string();
                        (
                            false,
                            if combined.is_empty() {
                                "等待 dsh 进程结束失败".to_string()
                            } else {
                                combined
                            },
                        )
                    }
                };

                plugins.push(PluginInstallStatus {
                    name: bundle.clone(),
                    ok,
                    message,
                });
            }
            Err(error) => plugins.push(PluginInstallStatus {
                name: bundle.clone(),
                ok: false,
                message: format!("启动 dsh 失败：{error}"),
            }),
        }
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

