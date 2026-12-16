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


/// 清掉老版本写在用户 PATH 里的 dsh 包装脚本（不再往 PATH 里塞东西）。
///
/// 以前这里会往 `~/.local/bin/dsh` 写一个 `#!/bin/sh exec <内置 node> <内置 dsh>`
/// 的包装，让终端直接能用内置 dsh。问题是这样一来客户端替用户做了决定：包装脚本
/// 在 PATH 里会**盖住**用户自己装的全局 dsh，用户既看不出来也没法选。
///
/// 现在内置 dsh 只落在应用自己的 runtime 目录里，用哪一份由「运行时来源」决定，
/// 客户端绝不改写用户的 PATH。这个函数只负责一件收尾的事：把历史遗留的包装脚本
/// 删掉，否则它还会继续盖住全局 dsh。只删我们自己生成的那种（带 runtime 路径 +
/// `exec … "$@"` 特征的脚本），用户自己的同名文件不动。
pub(crate) fn unlink_dsh_from_path(app: &AppHandle) {
    let _ = app;
    #[cfg(unix)]
    {
        let Some(home) = home_directory() else {
            return;
        };
        for bin_dir in [home.join(".local/bin"), home.join("bin")] {
            let target = bin_dir.join("dsh");
            let Ok(content) = fs::read_to_string(&target) else {
                continue;
            };
            let ours = content.starts_with("#!/bin/sh\nexec ")
                && content.contains("/runtime/")
                && content.trim_end().ends_with("\"$@\"");
            if ours {
                let _ = fs::remove_file(&target);
            }
        }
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

    // 用户在设置页手动添加的系统 dsh（独立 npm prefix / 任意目录）。
    // 放在托管内置之后、PATH 扫描之前：auto 模式仍保持「内置优先」，
    // 但这些显式路径会排在普通 PATH 候选前面。
    if let Some(app) = app {
        for custom in &load_runtime_preference(app).custom_system_dsh_paths {
            // 兼容用户登记的是安装根目录或版本父目录：展开为根布局/版本子目录下的 dsh 入口。
            for exe in expand_dsh_executables(&PathBuf::from(custom)) {
                push_unique(&mut candidates, exe);
            }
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
        // 内置模式：用户锁定的版本优先，其余从新到旧（历史行为是「最高版本胜出」）。
        RuntimeMode::Bundled => active_managed_dsh_version_paths(Some(app))
            .into_iter()
            .flat_map(|(_, version_dir)| {
                managed_dsh_names()
                    .into_iter()
                    .map(move |name| version_dir.join("node_modules/.bin").join(name))
            })
            .collect::<Vec<_>>(),
        RuntimeMode::System => selected_system_dsh(app)
            .into_iter()
            .collect::<Vec<_>>(),
        RuntimeMode::Auto => dsh_candidates(Some(app)),
    };

    candidates
        .into_iter()
        .find(|candidate| is_executable(candidate))
        .map(|program| DshCommand { program })
}


/// 「系统 dsh」模式实际要跑的那份：偏好里选过的路径优先，否则按
/// DSH_BIN → PATH / npm 全局的顺序取第一个可执行的。
///
/// 选过的路径被删掉或指向内置目录时自动忽略，免得一个坏偏好把运行时卡死。
pub(crate) fn selected_system_dsh(app: &AppHandle) -> Option<PathBuf> {
    if let Some(path) = load_runtime_preference(app).system_dsh_path {
        let chosen = PathBuf::from(path);
        if is_executable(&chosen) && !is_managed_candidate(app, &chosen) {
            return Some(chosen);
        }
    }
    dsh_candidates(Some(app))
        .into_iter()
        .filter(|candidate| !is_managed_candidate(app, candidate))
        .find(|candidate| is_executable(candidate))
}


/// 列出本机能被「系统 dsh」用到的每一份 dsh：版本、路径、来源、是否当前在用。
///
/// 系统的 dsh 没有 `runtime/dsh/<version>` 那种目录可枚举，只能从 DSH_BIN、
/// PATH 与 npm 全局目录里找可执行文件再一个个探测版本；探测失败也照样列出来
/// （用户至少能看到路径并选它），只是版本显示为未知。
pub(crate) fn system_dsh_versions(app: &AppHandle) -> Vec<SystemDshVersionInfo> {
    let active = selected_system_dsh(app).map(|path| normalize_path(&path));
    let custom_paths: Vec<PathBuf> = load_runtime_preference(app)
        .custom_system_dsh_paths
        .iter()
        .map(PathBuf::from)
        .collect();
    let mut seen = Vec::new();
    let mut versions = Vec::new();
    for candidate in dsh_candidates(Some(app)) {
        if is_managed_candidate(app, &candidate) || !is_executable(&candidate) {
            continue;
        }
        let normalized = normalize_path(&candidate);
        if seen.contains(&normalized) {
            continue;
        }
        seen.push(normalized.clone());
        let is_custom = custom_paths
            .iter()
            .any(|custom| normalize_path(custom) == normalized);
        // 优先直接读 package.json（零子进程、不会被挂起的 --version 拖住）；
        // 读不到（非标准布局/旧包）再退回命令行探测。
        let version = installed_dsh_version(&candidate)
            .or_else(|| dsh_probe_version(&candidate));
        versions.push(SystemDshVersionInfo {
            compatible: version
                .as_deref()
                .map(is_compatible_dsh_version)
                .unwrap_or(true),
            active: active.as_ref().is_some_and(|current| current == &normalized),
            origin: if is_custom {
                "custom".to_string()
            } else {
                system_dsh_origin(&candidate)
            },
            path: candidate.to_string_lossy().into_owned(),
            version,
            custom: is_custom,
        });
    }
    versions
}


/// 系统 dsh 的来源标识：`dsh_bin` / `npm_global` / `path`（前端负责翻译）。
fn system_dsh_origin(program: &Path) -> String {
    if let Some(value) = env::var_os("DSH_BIN") {
        if normalize_path(&PathBuf::from(value)) == normalize_path(program) {
            return "dsh_bin".to_string();
        }
    }
    #[cfg(windows)]
    if let Some(app_data) = env::var_os("APPDATA") {
        let npm_root = normalize_path(&PathBuf::from(app_data).join("npm"));
        if normalize_path(program).starts_with(&npm_root) {
            return "npm_global".to_string();
        }
    }
    "path".to_string()
}


/// 该候选是否落在应用托管的 runtime 目录内（用于「只用系统 dsh」时剔除内置）。
pub(crate) fn is_managed_candidate(app: &AppHandle, candidate: &Path) -> bool {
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
pub(crate) fn normalize_path(path: &Path) -> PathBuf {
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


/// `dsh --version` 探测的最长等待。挂起的 shim（例如全局 npm 版本在当前
/// 环境下启动即阻塞、不退出也不输出）不能让 `output()` 永久挂住命令线程，
/// 否则每次状态/版本列表刷新都会泄漏一个 cmd + node 进程。
const VERSION_PROBE_TIMEOUT: Duration = Duration::from_secs(6);
/// 成功探测结果缓存时长：版本号很少变化，避免轮询/版本列表反复起子进程。
const VERSION_PROBE_TTL_OK: Duration = Duration::from_secs(120);
/// 失败/超时结果缓存时长：短一些，用户修复后能较快重试，但不在坏路径上高频拉起。
const VERSION_PROBE_TTL_FAIL: Duration = Duration::from_secs(20);

#[derive(Clone)]
struct VersionProbeCacheEntry {
    version: Option<String>,
    expires_at: Instant,
}

static VERSION_PROBE_CACHE: std::sync::OnceLock<
    std::sync::Mutex<std::collections::HashMap<PathBuf, VersionProbeCacheEntry>>,
> = std::sync::OnceLock::new();

fn version_probe_cache(
) -> &'static std::sync::Mutex<std::collections::HashMap<PathBuf, VersionProbeCacheEntry>> {
    VERSION_PROBE_CACHE.get_or_init(|| std::sync::Mutex::new(std::collections::HashMap::new()))
}

/// 同一可执行路径的探测合并锁：缓存未命中时，多个并发调用（设置页刷新、状态轮询、
/// 安装后列表刷新）只允许一个真正 spawn `dsh --version`，其余等锁后走 double-check 缓存。
static VERSION_PROBE_INFLIGHT: std::sync::OnceLock<
    std::sync::Mutex<std::collections::HashMap<PathBuf, Arc<std::sync::Mutex<()>>>>,
> = std::sync::OnceLock::new();

fn version_probe_inflight(
) -> &'static std::sync::Mutex<
    std::collections::HashMap<PathBuf, Arc<std::sync::Mutex<()>>>,
> {
    VERSION_PROBE_INFLIGHT
        .get_or_init(|| std::sync::Mutex::new(std::collections::HashMap::new()))
}

fn cached_version_probe(program: &Path) -> Option<Option<String>> {
    let key = normalize_path(program);
    let now = Instant::now();
    let mut cache = version_probe_cache().lock().ok()?;
    if let Some(entry) = cache.get(&key) {
        if entry.expires_at > now {
            return Some(entry.version.clone());
        }
        cache.remove(&key);
    }
    None
}

fn store_version_probe(program: &Path, version: Option<String>) {
    let key = normalize_path(program);
    let ttl = if version.is_some() {
        VERSION_PROBE_TTL_OK
    } else {
        VERSION_PROBE_TTL_FAIL
    };
    if let Ok(mut cache) = version_probe_cache().lock() {
        cache.insert(
            key,
            VersionProbeCacheEntry {
                version,
                expires_at: Instant::now() + ttl,
            },
        );
    }
}

/// Read the version of a non-managed `dsh` binary by running `dsh --version`
/// once and parsing the trailing token. Returns `None` on any failure (bad
/// exit, unparsable output, timeout) so the caller can keep the safe default.
///
/// Results are cached per normalized path, and every probe is bounded by
/// [`VERSION_PROBE_TIMEOUT`]; a timed-out probe is killed together with its
/// process tree so a hanging shim cannot leak cmd/node processes.
pub(crate) fn dsh_probe_version(program: &Path) -> Option<String> {
    if let Some(cached) = cached_version_probe(program) {
        return cached;
    }

    // 取该路径专属的合并锁；锁只在取/建 entry 时短暂持有，真正的探测在 per-key 锁内进行，
    // 因此不同路径仍可并发探测。
    let key = normalize_path(program);
    let per_key = {
        let mut inflight = version_probe_inflight().lock().ok()?;
        inflight
            .entry(key)
            .or_insert_with(|| Arc::new(std::sync::Mutex::new(())))
            .clone()
    };
    let _guard = per_key.lock().ok()?;

    // 拿到锁后二次检查：前一个并发调用可能已经探测并写入缓存。
    if let Some(cached) = cached_version_probe(program) {
        return cached;
    }

    let result = probe_version_uncached(program);
    store_version_probe(program, result.clone());
    result
}

/// 安装完成后用 package.json 里的真实版本预热探测缓存，避免列表刷新时再去跑
/// 可能挂起的 `dsh --version`。
pub(crate) fn seed_version_probe_cache(program: &Path, version: String) {
    if !version.trim().is_empty() {
        store_version_probe(program, Some(version));
    }
}

fn probe_version_uncached(program: &Path) -> Option<String> {
    // 内置 dsh 的入口是 `.cmd` 垫片，直接执行会失败（os error 193），
    // 探活也必须换成 `node <包>/lib/bin.js`，否则「切换内置版本」后
    // 「当前生效版本」永远显示未知。
    let mut probe = if is_windows_script_command(program) {
        match script_entry(program) {
            Some((node, bin_js)) => {
                let mut command = hidden_command(&node);
                command.arg(bin_js);
                command
            }
            None => {
                // 与 spawn_dsh_with_patches 的兜底一致：按 <cmd 目录>/node_modules/
                // @deepseek-ai/dsh/lib/bin.js 找真实入口，避免直接 spawn .cmd 在
                // Windows 上因 os error 193（不是有效 Win32 程序）而探测失败。
                let dsh_root = program.parent().unwrap_or_else(|| Path::new("."));
                let fallback_bin = dsh_root
                    .join("node_modules")
                    .join("@deepseek-ai")
                    .join("dsh")
                    .join("lib")
                    .join("bin.js");
                if fallback_bin.is_file() {
                    let fallback_node = dsh_root.join("node.exe");
                    let node = if fallback_node.is_file() {
                        fallback_node
                    } else {
                        PathBuf::from("node")
                    };
                    let mut command = hidden_command(node);
                    command.arg(fallback_bin);
                    command
                } else {
                    hidden_command(program)
                }
            }
        }
    } else {
        hidden_command(program)
    };
    probe.arg("--version");
    apply_no_window(&mut probe);
    probe
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped());

    // 不能用 `output()`：挂起的 shim 会让它永不返回。这里用独立线程排空 stdout/stderr
    // （避免管道写满死锁），主线程 try_wait 轮询；超时直接终止进程树并回收，
    // 不再 spawn 会在本机崩溃的 taskkill。
    let mut child = match probe.spawn() {
        Ok(child) => child,
        Err(_) => return None,
    };
    let pid = child.id();

    let mut stdout_reader = child.stdout.take();
    let mut stderr_reader = child.stderr.take();
    let stdout_handle = std::thread::spawn(move || {
        let mut buf = Vec::new();
        if let Some(reader) = stdout_reader.as_mut() {
            let _ = std::io::Read::read_to_end(reader, &mut buf);
        }
        buf
    });
    let stderr_handle = std::thread::spawn(move || {
        let mut buf = Vec::new();
        if let Some(reader) = stderr_reader.as_mut() {
            let _ = std::io::Read::read_to_end(reader, &mut buf);
        }
        buf
    });

    let deadline = Instant::now() + VERSION_PROBE_TIMEOUT;
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) => {
                if Instant::now() >= deadline {
                    // 超时：先回收整棵进程树（dsh/npm 派生的子进程），再终止直接子进程。
                    crate::winproc::kill_process_tree(pid);
                    let _ = child.kill();
                    let _ = child.wait();
                    let _ = stdout_handle.join();
                    let _ = stderr_handle.join();
                    return None;
                }
                std::thread::sleep(Duration::from_millis(20));
            }
            Err(_) => {
                let _ = child.kill();
                let _ = stdout_handle.join();
                let _ = stderr_handle.join();
                return None;
            }
        }
    };

    let stdout_bytes = stdout_handle.join().unwrap_or_default();
    let _stderr_bytes = stderr_handle.join().unwrap_or_default();

    if !status.success() {
        return None;
    }
    let stdout = String::from_utf8_lossy(&stdout_bytes);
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


/// 有界执行 `taskkill /F /T`。正常情况下 taskkill 毫秒级返回；若系统错误报告
/// 弹窗、安全软件注入或内核态卡顿导致它挂起，不能让停止/退出/版本探测超时
/// 路径无限阻塞。超时后直接放弃等待（detach）：目标通常已被 /F 终止，残留
/// 进程也会在下次启动时由 reap 逻辑清理。
#[cfg(target_os = "windows")]
fn run_taskkill_tree_bounded(pid: u32, timeout: Duration) {
    let mut child = match hidden_command("taskkill")
        .args(["/F", "/T", "/PID", &pid.to_string()])
        .spawn()
    {
        Ok(child) => child,
        Err(_) => return,
    };
    let deadline = Instant::now() + timeout;
    loop {
        match child.try_wait() {
            Ok(Some(_)) => return,
            Ok(None) => {
                if Instant::now() >= deadline {
                    // taskkill 自身可能因系统错误弹窗/安全软件注入而挂起；
                    // 直接结束它，避免残留进程与模态框堆积。
                    let _ = child.kill();
                    let _ = child.wait();
                    return;
                }
                std::thread::sleep(Duration::from_millis(20));
            }
            Err(_) => return,
        }
    }
}

// Windows has no graceful TERM signal; taskkill /T /F atomically tears down
// the target process and all of its descendants in a single call.
#[cfg(target_os = "windows")]
pub(crate) fn terminate_dsh_web_process(pid: u32) {
    // 优先用 Toolhelp32 递归终止，不经过会在本机崩溃(0xc0000005)的 taskkill.exe；
    // 快照失败（系统异常/权限问题）时再退回有界 taskkill。
    if !crate::winproc::kill_process_tree(pid) {
        run_taskkill_tree_bounded(pid, Duration::from_secs(2));
    }
}

/// 有界等待子进程退出；超时后不再阻塞（前面已 taskkill /F 整棵树）。
fn wait_child_bounded(child: &mut std::process::Child, timeout: Duration) {
    let deadline = Instant::now() + timeout;
    loop {
        match child.try_wait() {
            Ok(Some(_)) => return,
            Ok(None) => {
                if Instant::now() >= deadline {
                    return;
                }
                std::thread::sleep(Duration::from_millis(20));
            }
            Err(_) => return,
        }
    }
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


/// 是否是 Windows 上的 `.cmd` / `.bat` 垫片。
///
/// 这类文件不能被 CreateProcess 直接执行（os error 193），启动与探活都要先换成
/// `node <包>/lib/bin.js`。
fn is_windows_script_command(program: &Path) -> bool {
    cfg!(windows)
        && program
            .extension()
            .and_then(|extension| extension.to_str())
            .is_some_and(|extension| {
                matches!(extension.to_ascii_lowercase().as_str(), "cmd" | "bat")
            })
}


/// 从垫片路径反推它所在包的 `node_modules` 目录。
///
/// 两种布局都要支持：
/// - npm 全局安装：`%APPDATA%\npm\dsh.cmd` 与 `node_modules` 同级；
/// - npm 装进项目目录（应用托管的内置 dsh）：`<版本>\node_modules\.bin\dsh.cmd`
///   在 `.bin` 下，`node_modules` 要再上跳一层。
fn script_node_modules(program: &Path) -> Option<PathBuf> {
    let directory = program.parent()?;
    let in_bin = directory
        .file_name()
        .is_some_and(|name| name.to_string_lossy().eq_ignore_ascii_case(".bin"));
    if in_bin {
        // <root>/node_modules/.bin/dsh.cmd -> <root>/node_modules
        return directory.parent().map(Path::to_path_buf);
    }

    // npm 全局 bin 目录（如 %APPDATA%\npm）里，dsh.cmd 与 node_modules 同级：
    // 真实包在 <npm>/node_modules/@deepseek-ai/dsh。旧实现直接返回 npm 目录，
    // 拼出 <npm>/@deepseek-ai/... 必然不存在，导致系统 dsh 版本探测失败、界面显示“未知”。
    let nested_node_modules = directory.join("node_modules");
    if nested_node_modules.is_dir() {
        return Some(nested_node_modules);
    }

    // 少数布局下 dsh.cmd 直接放在 node_modules 内（目录本身就是 node_modules）。
    if directory.join("@deepseek-ai").join("dsh").is_dir() {
        return Some(directory.to_path_buf());
    }

    // 最后回退到垫片所在目录，兼容未知/旧布局（由调用方再拼 node_modules）。
    Some(directory.to_path_buf())
}


/// 垫片对应的真实入口：`(node 可执行文件, 包内 bin.js)`。
///
/// 找不到包内 `bin.js` 时返回 None，让调用方退回旧行为（按 `.cmd` 与
/// `node_modules` 同级去拼）。node 优先用包内自带的，没有就用应用托管的 Node。
fn script_entry(program: &Path) -> Option<(PathBuf, PathBuf)> {
    let node_modules = script_node_modules(program)?;
    let bin_js = node_modules.join("@deepseek-ai").join("dsh").join("lib").join("bin.js");
    if !bin_js.is_file() {
        return None;
    }
    let bundled_node = node_modules.join("node.exe");
    let managed_node = managed_node_bin_directories(None)
        .into_iter()
        .map(|directory| directory.join("node.exe"))
        .find(|candidate| candidate.is_file());
    // 系统/自定义 dsh 既没有包内 node.exe、也没有应用托管 Node 时，回退到
    // PATH 上的 node（Windows 由 Command 按 PATHEXT 解析 node.exe）。不能直接
    // `?` 放弃，否则全局 npm 安装且未下载内置运行时的用户会探测不到版本。
    let node = if bundled_node.is_file() {
        bundled_node
    } else if let Some(managed) = managed_node {
        managed
    } else {
        PathBuf::from("node")
    };
    Some((node, bin_js))
}


#[cfg(test)]
mod script_layout_tests {
    use super::*;

    fn unique_temp_dir(label: &str) -> PathBuf {
        let mut dir = std::env::temp_dir();
        dir.push(format!(
            "dsh-script-layout-{}-{}-{}",
            std::process::id(),
            label,
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or(0)
        ));
        std::fs::create_dir_all(&dir).expect("create temp dir");
        dir
    }

    fn touch(path: &Path) {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).expect("create parent dirs");
        }
        std::fs::write(path, b"").expect("write placeholder file");
    }

    #[test]
    fn global_npm_layout_resolves_nested_node_modules() {
        // %APPDATA%\npm\dsh.cmd 与 %APPDATA%\npm\node_modules 同级。
        let root = unique_temp_dir("global-npm");
        let npm = root.join("npm");
        let cmd = npm.join("dsh.cmd");
        touch(&cmd);
        touch(&npm.join("node_modules/@deepseek-ai/dsh/lib/bin.js"));

        let resolved = script_node_modules(&cmd).expect("node_modules dir");
        assert_eq!(resolved, npm.join("node_modules"));

        // 修复后 script_entry 必须能找到 bin.js；node 可能是托管/系统 node，
        // 也可能是 PATH 回退的裸 "node"，二者都算成功。
        let (node, bin_js) = script_entry(&cmd).expect("script entry");
        assert!(
            bin_js.ends_with(Path::new("@deepseek-ai/dsh/lib/bin.js")),
            "bin.js 路径错误：{}",
            bin_js.display()
        );
        assert!(
            node.is_file() || node == PathBuf::from("node"),
            "node 应为真实文件或 PATH 回退：{}",
            node.display()
        );

        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn project_bin_layout_resolves_parent_node_modules() {
        // <root>/node_modules/.bin/dsh.cmd
        let root = unique_temp_dir("project-bin");
        let cmd = root.join("node_modules").join(".bin").join("dsh.cmd");
        touch(&cmd);
        touch(&root.join("node_modules/@deepseek-ai/dsh/lib/bin.js"));

        let resolved = script_node_modules(&cmd).expect("node_modules dir");
        assert_eq!(resolved, root.join("node_modules"));

        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn node_modules_self_layout_returns_directory() {
        // dsh.cmd 直接位于 node_modules 内（目录本身就是 node_modules）。
        let root = unique_temp_dir("self-nm");
        let nm = root.join("node_modules");
        let cmd = nm.join("dsh.cmd");
        touch(&cmd);
        touch(&nm.join("@deepseek-ai/dsh/lib/bin.js"));

        let resolved = script_node_modules(&cmd).expect("node_modules dir");
        assert_eq!(resolved, nm);

        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn unknown_layout_falls_back_to_cmd_parent() {
        let root = unique_temp_dir("unknown");
        let dir = root.join("bin");
        let cmd = dir.join("dsh.cmd");
        touch(&cmd);

        let resolved = script_node_modules(&cmd).expect("fallback parent");
        assert_eq!(resolved, dir);

        let _ = std::fs::remove_dir_all(&root);
    }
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
    let is_windows_script = is_windows_script_command(&command.program);

    let mut process = if is_windows_script {
        // 优先按「垫片所在包的 node_modules」找真实入口。
        // 旧写法假定 `dsh.cmd` 与 `node_modules` 同级（npm 全局装的 `%APPDATA%\npm\dsh.cmd`
        // 就是这样），但应用托管的那份是 npm 装进版本目录的产物，垫片落在
        // `<版本>\node_modules\.bin\dsh.cmd`，再拼一次 node_modules 就成了
        // `.bin\node_modules\@deepseek-ai\dsh\lib\bin.js`，dsh 一启动就 MODULE_NOT_FOUND。
        match script_entry(&command.program) {
            Some((node, bin_js)) => {
                let mut process = hidden_command(&node);
                process.arg(&bin_js);
                process
            }
            None => {
                let dsh_root = command.program.parent().unwrap();
                let bin_js = dsh_root.join("node_modules").join("@deepseek-ai").join("dsh").join("lib").join("bin.js");
                let node_exe = dsh_root.join("node.exe");
                let managed_node = managed_node_bin_directories(Some(app)).first().map(|dir| dir.join("node.exe"));
                let node = if node_exe.exists() { node_exe } else { managed_node.unwrap_or_else(|| PathBuf::from("node")) };
                let mut process = hidden_command(&node);
                process.arg(&bin_js);
                process
            }
        }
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
        // 进程活着但还在冷启动（建 bundle / 加载插件）时是 false：前端据此
        // 保持「启动中」并且先不挂 Web UI，避免 iframe 提前命中反代失败。
        ready: running && state.harness_ready.load(Ordering::Acquire),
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


/// 停止 Harness 后确认其监听端口已释放。
///
/// `taskkill /T`（Windows）/ 进程组 TERM（Unix）通常会立刻关闭监听 socket，但
/// 偶尔会有脱离进程树的 dsh worker 仍占着端口（下次启动 EADDRINUSE），或端口处于
/// 短暂 TIME_WAIT。处理顺序：
/// 1. 先短轮询等待端口可绑定——正常情况下第一次检查就通过，不拖慢停止；
/// 2. 仍被占用时，复用启动前的 dsh 进程识别逻辑清理残留的 dsh web 进程（只匹配
///    本应用管理的 dsh 命令行与端口区间，不会杀无关程序），再等一轮；
/// 3. 最终仍不可用只记录告警（可能是 TIME_WAIT 或外部程序占用），不阻塞停止；
///    下次启动本就会 reap 残留并在 PORT_START..=PORT_END 间自动选端口。
fn confirm_port_released_after_stop(app: &AppHandle, state: &HarnessState, port: u16) {
    if port == 0 {
        return;
    }
    let wait_available = |timeout_ms: u64| -> bool {
        let deadline = Instant::now() + Duration::from_millis(timeout_ms);
        loop {
            if is_port_available(port) {
                return true;
            }
            if Instant::now() >= deadline {
                return false;
            }
            std::thread::sleep(Duration::from_millis(100));
        }
    };

    if wait_available(2000) {
        return;
    }

    // 端口仍被占用：尝试清理脱离进程树的 dsh web 残留。
    let reaped = reap_existing_dsh_web_processes(app);
    if !reaped.is_empty() {
        emit_log(
            app,
            &state.logs,
            "desk",
            format!("停止后端口 {port} 仍被占用，已清理残留 dsh 进程：{reaped:?}"),
        );
    }

    if wait_available(1500) {
        emit_log(app, &state.logs, "desk", format!("端口 {port} 已释放。"));
    } else {
        emit_log(
            app,
            &state.logs,
            "desk",
            format!(
                "端口 {port} 暂时无法绑定（可能处于 TIME_WAIT 或被其他程序占用）；下次启动会自动清理残留并在 {PORT_START}–{PORT_END} 中选择可用端口。"
            ),
        );
    }
}

/// 停止 Harness 的行为选项。
#[derive(Clone, Copy)]
struct StopOptions {
    /// 杀进程树 / 等待子进程退出的最长时间；超时即放弃，避免 taskkill 崩溃
    /// 弹窗或子进程卡死把停止、切换、退出链路无限拖住。
    kill_timeout: Duration,
    /// 停止后是否等待端口释放并 reap 残留进程。正常停止/重启/切换需要；
    /// 应用退出时不必等待（下次启动会 reap），以保证进程快速退出。
    confirm_port: bool,
}

impl Default for StopOptions {
    fn default() -> Self {
        Self {
            kill_timeout: Duration::from_secs(2),
            confirm_port: true,
        }
    }
}

pub(crate) fn stop_harness_inner(app: &AppHandle, state: &HarnessState) {
    stop_harness_with_options(app, state, StopOptions::default());
}

/// 应用退出专用：更短的杀进程上限，且不等待端口释放，确保退出不被阻塞。
pub(crate) fn stop_harness_for_exit(app: &AppHandle, state: &HarnessState) {
    stop_harness_with_options(
        app,
        state,
        StopOptions {
            kill_timeout: Duration::from_secs(1),
            confirm_port: false,
        },
    );
}

fn stop_harness_with_options(
    app: &AppHandle,
    state: &HarnessState,
    options: StopOptions,
) {
    // 停掉即不再「就绪」：重启/自愈期间界面要回到「启动中」，别留着旧的就绪态。
    state.harness_ready.store(false, Ordering::Release);
    // 先记下停止前的端口，供杀进程后确认释放（随后会把 state.port 清零）。
    let stopped_port = state.port.load(Ordering::Relaxed);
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
                // hidden_command 已带 CREATE_NO_WINDOW；内部有超时，taskkill 自身
                // 崩溃/挂起时不会无限阻塞退出或切换。
                run_taskkill_tree_bounded(pid, options.kill_timeout);
            }
            #[cfg(unix)]
            {
                let _ = hidden_command("/bin/kill")
                    .args(["-TERM", &format!("-{}", child.id())])
                    .status();
            }
            let _ = child.kill();
            wait_child_bounded(&mut child, options.kill_timeout);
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

    if options.confirm_port {
        // 确认监听端口已释放，避免残留 worker 导致下次启动 EADDRINUSE。
        confirm_port_released_after_stop(app, state, stopped_port);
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

/// 系统/自定义 dsh 明确损坏时，后端在启动失败错误里携带的稳定机器可读标记。
/// 前端据此触发「持久化切到自动来源 + 离线优先/联网安装 + 重启」的恢复流程；
/// 前端不要匹配中文文案，只匹配这个常量。
pub(crate) const SYSTEM_RUNTIME_BROKEN_MARKER: &str = "RUNTIME_SYSTEM_BROKEN";

/// 系统/自定义 dsh 进程能被拉起、但在静默宽限内端口无任何 HTTP 响应且未输出
/// `dsh web:`（Web 依赖挂起、锁等待、CPU/内存耗尽等）。与「明确损坏」区分：损坏是
/// 入口缺失/无法执行，挂起是启动期卡住。两者都走自动恢复通道，但静默挂起在一次
/// 应用会话内只自动回退一次（见 `hang_auto_fallback_used`），避免反复冷启动形成循环。
pub(crate) const SYSTEM_RUNTIME_HANG_MARKER: &str = "RUNTIME_SYSTEM_HANG";

/// 普通启动 / 重启遇到静默超时、且用户关闭了「启动超时自动重试」时，后端在错误里
/// 携带的前端控制标记：前端 `startWithRetry` 据此立即停止退避重试、直接展示失败。
/// 该标记不能加入 `strip_runtime_recovery_markers`（前端要先识别），由前端抛出前剥离。
pub(crate) const STARTUP_HANG_NO_RETRY_MARKER: &str = "RUNTIME_STARTUP_HANG_NO_RETRY";

/// 会话已自动回退过一次后，把错误里的机器可读恢复标记剥掉，使前端/崩溃守护不再
/// 触发第二次自动恢复；中文说明保留并直接展示给用户。
fn strip_runtime_recovery_markers(message: &str) -> String {
    message
        .replace(&format!("[{SYSTEM_RUNTIME_BROKEN_MARKER}]"), "")
        .replace(&format!("[{SYSTEM_RUNTIME_HANG_MARKER}]"), "")
        .trim()
        .to_string()
}

/// 进程能被拉起但「启动后立即退出」时，判断是否为 dsh 入口自身损坏。
///
/// 只认最确定的入口级信号：Node 找不到 dsh 核心模块（且带核心入口特征，避免把
/// 工作台插件缺失误判成运行时损坏），或 Windows 的 `.cmd` shim 已失效（命令/路径
/// 不存在）。端口占用、profile 不兼容、启动超时等不在此列，不会触发自动切换。
fn detect_broken_entry_stderr(stderr: &str) -> Option<&'static str> {
    let lower = stderr.to_lowercase();
    let module_missing = lower.contains("cannot find module")
        || lower.contains("module_not_found")
        || lower.contains("cannot find package");
    // requireStack 为空、错误路径指向 @deepseek-ai/dsh 或其 bin.js，才是入口缺失。
    let core_entry = lower.contains("@deepseek-ai/dsh")
        || lower.contains("lib/bin.js")
        || lower.contains("requirestack: []");
    if module_missing && core_entry {
        return Some("入口模块缺失（MODULE_NOT_FOUND）");
    }
    if lower.contains("is not recognized as an internal or external command")
        || lower.contains("不是内部或外部命令")
        || lower.contains("the system cannot find the file")
        || lower.contains("the system cannot find the path")
        || lower.contains("系统找不到指定的文件")
        || lower.contains("系统找不到指定的路径")
    {
        return Some("可执行文件或其路径不存在");
    }
    None
}

/// `spawn` 阶段就失败（进程根本没起来）时，判断是否为可执行文件缺失/无权限。
fn detect_unexecutable_spawn_error(error: &str) -> Option<&'static str> {
    let lower = error.to_lowercase();
    if lower.contains("no such file or directory")
        || lower.contains("the system cannot find the file")
        || lower.contains("the system cannot find the path")
        || lower.contains("系统找不到指定的文件")
        || lower.contains("系统找不到指定的路径")
        || lower.contains("program not found")
    {
        return Some("可执行文件或其路径不存在");
    }
    if lower.contains("permission denied")
        || lower.contains("eacces")
        || lower.contains("拒绝访问")
    {
        return Some("没有执行或读取权限");
    }
    None
}

/// 综合判断本轮退出是否为「系统/自定义 dsh 明确损坏」：来源非内置，且累积 stderr
/// 命中入口模块缺失 / shim 失效。供启动失败分支与崩溃自愈守护共用，避免两处判定
/// 不一致。spawn 阶段就失败（ENOENT/EACCES）没有 stderr，由调用方另行置位。
pub(crate) fn current_exit_is_broken(
    app: &AppHandle,
    state: &HarnessState,
    command: Option<&DshCommand>,
) -> bool {
    if dsh_source(app, command) == RuntimeSource::Bundled {
        return false;
    }
    let stderr = state
        .last_stderr
        .lock()
        .map(|buf| buf.clone())
        .unwrap_or_default();
    detect_broken_entry_stderr(&stderr).is_some()
}

/// 启动 Harness。
///
/// `auto_recover` 区分调用场景：
/// - `true`：用户主动「切换」运行时（select / set path / remove / set version）。系统
///   dsh 明确损坏或静默超时时，按用户开关自动切到自动来源、离线优先准备可用运行时
///   并重试一次；静默超时在一次应用会话内只回退一次。
/// - `false`：普通启动 / 重启（含开机自启）。不自动更改来源，剥离机器标记后把错误
///   交给前端原有退避重试与崩溃自愈守护，避免在用户没有要求切换时擅自改来源。
///
/// 恢复与安装均幂等，并发调用由 lifecycle / install 锁收敛。
pub(crate) async fn start_with_broken_runtime_recovery(
    app: &AppHandle,
    state: &HarnessState,
    auto_recover: bool,
) -> Result<HarnessStatus, String> {
    match start_harness_inner(app, state).await {
        Ok(status) => Ok(status),
        Err(first) => {
            if !first.contains(SYSTEM_RUNTIME_BROKEN_MARKER) {
                return Err(first);
            }
            let is_hang = first.contains(SYSTEM_RUNTIME_HANG_MARKER);

            // 普通启动 / 重启：不自动回退。默认剥离恢复标记，前端按原有退避重试处理；
            // 若用户关闭了「启动超时自动重试」，则对静默超时保留快速失败标记，让前端
            // 首次判定超时即停止重试（中文原因仍保留，标记由前端展示前剥离）。
            if !auto_recover {
                if is_hang && !crate::runtime::retry_on_startup_hang_enabled(app) {
                    let clean = strip_runtime_recovery_markers(&first);
                    emit_log(
                        app,
                        &state.logs,
                        "desk",
                        "用户已关闭启动超时自动重试，本次超时不重试，直接返回失败。",
                    );
                    return Err(format!("[{STARTUP_HANG_NO_RETRY_MARKER}] {clean}"));
                }
                return Err(strip_runtime_recovery_markers(&first));
            }

            // 切换场景：按失败类型读取用户开关（明确损坏 / 静默超时相互独立）。
            if !crate::runtime::auto_fallback_enabled(app, is_hang) {
                let message = strip_runtime_recovery_markers(&first);
                emit_log(
                    app,
                    &state.logs,
                    "desk",
                    if is_hang {
                        "用户已关闭「超时自动回退」，切换失败直接返回错误。"
                    } else {
                        "用户已关闭「损坏自动回退」，切换失败直接返回错误。"
                    },
                );
                return Err(message);
            }

            // 静默挂起：一次应用会话只自动回退一次（仅切换路径会走到这里）。swap 返回
            // 旧值，若此前已用过，说明 recover 后仍未就绪（或 auto 也回落到系统 dsh
            // 再次挂起），此时剥离恢复标记直接报错，不再 recover/重启，杜绝循环。
            if is_hang
                && state
                    .hang_auto_fallback_used
                    .swap(true, Ordering::AcqRel)
            {
                let message = strip_runtime_recovery_markers(&first);
                emit_log(
                    app,
                    &state.logs,
                    "desk",
                    "系统 dsh 启动超时，且本会话已自动切换过一次，不再重复自动切换。",
                );
                return Err(message);
            }

            emit_log(
                app,
                &state.logs,
                "desk",
                if is_hang {
                    "系统 dsh 启动超时/无响应，开始自动切换到可用运行时…"
                } else {
                    "系统 dsh 损坏，开始自动切换到可用运行时…"
                },
            );
            if let Err(recover_error) =
                crate::runtime::recover_system_runtime_inner(app, state, is_hang).await
            {
                // 后端已尝试过自动恢复（无论成败），剥离机器标记，避免前端 catch 再兜底
                // 触发一次重复切换/下载；原始中文原因与恢复失败原因一并展示。
                return Err(format!(
                    "{}；自动切换运行时失败：{recover_error}",
                    strip_runtime_recovery_markers(&first)
                ));
            }
            // 复位崩溃计数与自动安全模式，避免自愈守护与恢复后的首次启动竞争。
            state.consecutive_crashes.store(0, Ordering::Release);
            state.safe_mode_auto.store(false, Ordering::Release);
            start_harness_inner(app, state).await
        }
    }
}

#[cfg(test)]
mod broken_runtime_detection_tests {
    use super::{
        detect_broken_entry_stderr, detect_unexecutable_spawn_error,
        strip_runtime_recovery_markers, SYSTEM_RUNTIME_BROKEN_MARKER,
        SYSTEM_RUNTIME_HANG_MARKER,
    };

    #[test]
    fn detects_missing_core_module_from_real_shim_error() {
        // 复现本机损坏的 .bin/dsh.cmd：shim 把路径拼成 .bin\node_modules\...，
        // Node 报 Cannot find module 且指向 @deepseek-ai/dsh 的入口。
        let stderr = "Error: Cannot find module '@deepseek-ai/dsh/lib/bin.js'\n\
             Require stack:\n- ";
        assert!(detect_broken_entry_stderr(stderr).is_some());
    }

    #[test]
    fn does_not_treat_missing_plugin_module_as_runtime_broken() {
        // 工作台插件缺失：既没有 @deepseek-ai/dsh / lib/bin.js，也不是空 requireStack。
        let stderr = "Error: Cannot find module 'some-workspace-plugin'\n\
             Require stack:\n- /app/plugins/index.js";
        assert!(detect_broken_entry_stderr(stderr).is_none());
    }

    #[test]
    fn does_not_flag_port_profile_or_timeout() {
        assert!(detect_broken_entry_stderr("EADDRINUSE: port 3080 already in use").is_none());
        assert!(detect_broken_entry_stderr("profile is not a web type").is_none());
        assert!(detect_broken_entry_stderr("timed out waiting for ready").is_none());
    }

    #[test]
    fn detects_windows_shim_missing() {
        assert!(
            detect_broken_entry_stderr("'dsh' is not recognized as an internal or external command")
                .is_some()
        );
        assert!(detect_broken_entry_stderr("系统找不到指定的文件。").is_some());
    }

    #[test]
    fn detects_spawn_enoent_and_eacces() {
        assert!(
            detect_unexecutable_spawn_error("No such file or directory (os error 2)").is_some()
        );
        assert!(
            detect_unexecutable_spawn_error("Permission denied (os error 13)").is_some()
        );
        // 端口占用等运行期错误不属于「无法执行」。
        assert!(detect_unexecutable_spawn_error("address already in use").is_none());
    }

    #[test]
    fn strips_recovery_markers_but_keeps_human_message() {
        let raw = format!(
            "[{SYSTEM_RUNTIME_BROKEN_MARKER}][{SYSTEM_RUNTIME_HANG_MARKER}] 系统 dsh 启动超时"
        );
        assert_eq!(
            strip_runtime_recovery_markers(&raw),
            "系统 dsh 启动超时"
        );
        // 没有恢复标记的普通错误原样返回（trim 掉首尾空白）。
        assert_eq!(
            strip_runtime_recovery_markers("  端口被占用  "),
            "端口被占用"
        );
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
    // 新一轮启动：清除上一轮的损坏熔断标记；若本轮再次明确损坏，会在失败分支重新置位。
    state.runtime_broken.store(false, Ordering::Release);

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
    // 老版本会往 ~/.local/bin 塞 dsh 包装脚本，顺手清掉，别让它盖住用户的全局 dsh。
    unlink_dsh_from_path(app);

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
    // 新进程从「未就绪」开始：上一次的 ready 不能继承，否则冷启动期间界面会
    // 以为已经能用，提前挂上 Web UI。
    state.harness_ready.store(false, Ordering::Release);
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
        // 仅当实际来源不是内置、且 spawn 错误明确指向可执行文件缺失/无权限时，
        // 才打上「可自动恢复」标记；其余启动错误保持原文，避免误切换来源。
        let source = dsh_source(app, Some(&command));
        let reason = if source != RuntimeSource::Bundled {
            detect_unexecutable_spawn_error(&error.to_string())
        } else {
            None
        };
        if reason.is_some() {
            state.runtime_broken.store(true, Ordering::Release);
        }
        let message = match reason {
            Some(reason) => format!(
                "[{SYSTEM_RUNTIME_BROKEN_MARKER}] 系统 dsh 无法启动（{reason}）：{error}"
            ),
            None => format!("启动 dsh 失败：{error}"),
        };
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
    // 冷启动时 dsh 可能要构建 client bundles，实测系统 dsh 首次启动能到 90s 以上；
    // 之前 120s 上限 + 60s「没打印 dsh web: 就当不是 Web」的宽限，会在真正的
    // 慢冷启动上抢先杀掉进程（杀掉后下次还得重来）。这里把两者分开：
    // - 明确是 TUI/CLI 型的 profile：短宽限快速失败（本来也内嵌不了）；
    // - 其余 profile：宽限放到 READY_DEADLINE_SECS，且只要端口已经回过任何 HTTP
    //   响应，就认定「Web 服务是活的」，不再按「没打印 dashboard 行」判死。
    let deadline = Instant::now() + Duration::from_secs(READY_DEADLINE_SECS);
    let start = Instant::now();
    let mut last_detail_log = Instant::now() - Duration::from_secs(10);
    let grace = Duration::from_secs(if is_cli_profile_name(&profile) {
        CLI_PROFILE_GRACE_SECS
    } else {
        NON_WEB_PROBE_GRACE_SECS
    });
    // 本轮之前是否有过任何 HTTP 响应（含 401 / 404）：有就说明 Web 服务已在监听。
    let mut web_responded = false;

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
            // 进程已退出且不是 CLI 型 profile：再看 stderr 是否为系统 dsh 入口
            // 自身损坏（模块缺失 / shim 失效）。仅非内置来源才标记可自动恢复，
            // 内置运行时损坏时不应把来源切走（切走也没有别的可用版本）。
            let stderr_tail = state
                .last_stderr
                .lock()
                .map(|buf| buf.clone())
                .unwrap_or_default();
            let source = dsh_source(app, Some(&command));
            let broken_reason = if source != RuntimeSource::Bundled {
                detect_broken_entry_stderr(&stderr_tail)
            } else {
                None
            };
            if broken_reason.is_some() {
                state.runtime_broken.store(true, Ordering::Release);
            }
            let message = match broken_reason {
                Some(reason) => format!(
                    "[{SYSTEM_RUNTIME_BROKEN_MARKER}] 系统 dsh 无法运行（{reason}），将自动切换到可用运行时。"
                ),
                None => "dsh 启动后立即退出，请查看日志获取详细信息。".to_string(),
            };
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
                    Ok(response) => {
                        web_responded = true;
                        (
                            false,
                            format!("已捕获 token，但 /?token=T 返回 {}", response.status()),
                        )
                    }
                    Err(error) => (false, format!("auth 探活失败：{error}")),
                }
            }
            None => match client.get(&url).send().await {
                Ok(response) if response.status().is_success() => {
                    web_responded = true;
                    (true, "root 200".to_string())
                }
                Ok(response) if response.status() == reqwest::StatusCode::UNAUTHORIZED => {
                    web_responded = true;
                    (
                        false,
                        "root 返回 401（鉴权版 dsh 已响应，但 stdout 尚未捕获 token）".to_string(),
                    )
                }
                Ok(response) => {
                    web_responded = true;
                    (false, format!("root 返回 {}", response.status()))
                }
                Err(error) => (false, format!("root 探活失败：{error}")),
            },
        };

        if ready {
            state.harness_ready.store(true, Ordering::Release);
            emit_log(app, &state.logs, "desk", format!("Harness 已就绪：{url}"));
            // 服务能起来，但工作台的某些插件包可能已被 dsh 跳过（stderr 里有
            // `skipping profile bundle`）：对用户是「插件没生效」，对管控端是区间配错。
            spawn_workspace_compat_report(app, state, &profile);
            return Ok(snapshot(state));
        }

        // 宽限判定：超时仍没见到 `dsh web:` 行，且端口一次都没回过 HTTP —— 说明这个
        // profile 根本没以 Web 服务模式起来（纯终端/TUI 型，或 Web 依赖静默挂起），
        // 本应用无法内嵌，快速失败而不是把进程空转到 deadline。端口只要回过任何响应
        // （401/404 都算服务在跑），就不在这里判死，交给下面的 deadline。
        let non_web_by_grace = !web_responded
            && !state.web_server_announced.load(Ordering::Acquire)
            && Instant::now().duration_since(start) >= grace;
        if non_web_by_grace {
            state.last_profile_is_web.store(false, Ordering::Release);
            // 仅「系统/自定义来源 + 非终端/TUI 型 profile」的静默挂起才纳入自动回退：
            // 内置超时不把来源切走（切走也没有别的可用版本）；用户主动选的 TUI/CLI
            // profile 本就无法内嵌，不应被当成运行时故障自动切换。
            let source = dsh_source(app, Some(&command));
            let auto_recoverable_hang = source != RuntimeSource::Bundled
                && !is_cli_profile_name(&profile);
            let already_fell_back = state
                .hang_auto_fallback_used
                .load(Ordering::Acquire);
            let message = if auto_recoverable_hang {
                // 带稳定标记，由 start_with_broken_runtime_recovery 统一裁决是否真正恢复；
                // 会话内只恢复一次（swap 熔断）。已用过时文案明确告知用户不再自动切换。
                if already_fell_back {
                    format!(
                        "[{}][{}] 系统 dsh 在 {} 秒内仍未以 Web 服务模式启动（端口无响应、未输出 `dsh web:` 行）。本会话已自动切换过一次，为避免反复冷启动不再自动切换；请在设置中手动选择其他运行时，或检查系统 dsh 日志、锁文件与 CPU/内存占用。",
                        SYSTEM_RUNTIME_BROKEN_MARKER,
                        SYSTEM_RUNTIME_HANG_MARKER,
                        grace.as_secs()
                    )
                } else {
                    format!(
                        "[{}][{}] 系统 dsh 在 {} 秒内未以 Web 服务模式启动（端口无响应、未输出 `dsh web:` 行），可能是启动依赖挂起、锁占用或系统资源不足；将自动切换到可用运行时。",
                        SYSTEM_RUNTIME_BROKEN_MARKER,
                        SYSTEM_RUNTIME_HANG_MARKER,
                        grace.as_secs()
                    )
                }
            } else {
                format!(
                    "profile「{profile}」在 {} 秒内未以 Web 服务模式启动（端口无响应，dsh 也未输出 `dsh web:` 行），本应用无法内嵌其界面。可能是终端 / TUI 型 profile，或其 Web 服务未能正常启动；如需使用请在终端直接运行 dsh 排查。",
                    grace.as_secs()
                )
            };
            // 先杀进程树并确认端口释放（stop_harness_inner 内已含），把 CPU/端口/锁
            // 让出来，再决定是否自动切换，避免资源被挂起进程持续占用。
            stop_harness_inner(app, state);
            set_last_error(state, Some(message.clone()));
            emit_log(app, &state.logs, "desk", &message);
            return Err(message);
        }

        // 每 ~5s 记录一次探活明细，便于定位「活而不就绪」的根因。
        if Instant::now().duration_since(last_detail_log) >= Duration::from_secs(5) {
            emit_log(app, &state.logs, "desk", format!("dsh 探活中（{detail}）"));
            last_detail_log = Instant::now();
        }

        if Instant::now() >= deadline {
            // 超过 READY_DEADLINE_SECS 仍未就绪。若 dsh 从未输出 `dsh web:` 这一行，
            // 说明它根本没以 Web 服务模式启动——本应用无法内嵌。置
            // last_profile_is_web=false 使崩溃自愈守护跳过自动重启/安全模式，避免对
            // 永不就绪的进程反复拉起（最多近 10 分钟）。
            if !state.web_server_announced.load(Ordering::Acquire) {
                state.last_profile_is_web.store(false, Ordering::Release);
                let message = format!(
                    "profile「{profile}」在 {READY_DEADLINE_SECS} 秒内未以 Web 服务模式启动（dsh 未输出 `dsh web:` 行），本应用无法内嵌其界面。可能是终端 / TUI 型 profile，或其 Web 服务未能正常启动；如需使用请在终端直接运行 dsh 排查。"
                );
                stop_harness_inner(app, state);
                set_last_error(state, Some(message.clone()));
                emit_log(app, &state.logs, "desk", &message);
                return Err(message);
            }
            let message = format!("dsh 在 {READY_DEADLINE_SECS} 秒内未就绪：{url}（{detail}）");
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
// 宽限时间：启动后超过该时长仍未见到 dsh 打印的 `dsh web:` 行、且端口一次都没回过
// HTTP，才判定为"非 Web profile"（Web 依赖静默挂起等）。纯终端/TUI 型 profile 走
// 更短的 CLI_PROFILE_GRACE_SECS 快速失败。
//
// 取值需在"快速失败"与"不误杀慢冷构建的 Web profile"之间权衡：实测系统 dsh 首次
// 启动（构建 client bundles + 加载 12 个 profile）能到 90s 以上，所以这里放到 150s；
// 只要端口已经回过 401/404 这类响应，就不会在这里被杀，而是继续等到
// READY_DEADLINE_SECS。
pub(crate) const NON_WEB_PROBE_GRACE_SECS: u64 = 150;
// TUI / CLI 型 profile（tui、wall-acp 之类）不值得等：它们不会打印 `dsh web:`，
// 端口也不会响应，25s 足够确认（dsh 若因不认 --port 会立刻退出，另有分支处理）。
pub(crate) const CLI_PROFILE_GRACE_SECS: u64 = 25;
// Web 服务就绪的总上限，从启动（含 Node 拉起、插件加载、client bundle 构建）算起。
pub(crate) const READY_DEADLINE_SECS: u64 = 240;


/// 名字启发式：确定不会提供 Web 界面的 profile（tui / wall-acp 之类）。
///
/// 只用来决定「失败得多快」，不参与「是不是 Web」的最终判断 —— 那仍由运行时的
/// 端口探测与 `dsh web:` 行决定，避免又出现当年把 `wall` 误判成非 Web 的问题。
pub(crate) fn is_cli_profile_name(profile: &str) -> bool {
    let name = profile.trim().to_ascii_lowercase();
    name == "acp" || name.ends_with("-acp") || name.contains("tui")
}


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
            // 系统/自定义 dsh 明确损坏（入口缺失/无法执行）：退避重启与安全模式都
            // 无法修复，先熔断普通自愈，改为持久化切 auto、离线优先安装并只重试一次，
            // 避免坏 shim 被反复拉起。前端在线时启动命令的恢复逻辑也会做同样的事；
            // 这里兜底无人值守 / 前端未自动启动的场景。安装与启动均幂等，并发由锁收敛。
            let broken = state.runtime_broken.load(Ordering::Acquire)
                || current_exit_is_broken(&app, &state, dsh_command(&app).as_ref());
            if broken {
                state.runtime_broken.store(true, Ordering::Release);
                // 用户关闭了自动回退：无人值守时也不自动切来源/重启，通知一次后挂起，
                // 等用户手动启动成功再复位，避免对坏 shim 反复拉起。
                if !crate::runtime::auto_fallback_enabled(&app, false) {
                    let english = current_language(&state) == "en";
                    let title = if english {
                        "System dsh failed to start"
                    } else {
                        "系统 dsh 启动失败"
                    };
                    let body = if english {
                        "Automatic runtime fallback is turned off. Please choose a runtime manually in Settings."
                    } else {
                        "已关闭启动失败自动回退，请在设置中手动选择可用运行时。"
                    };
                    notify_system(&app, &state, title, body);
                    emit_log(
                        &app,
                        &state.logs,
                        "desk",
                        "已关闭自动回退：不自动切换/重启，挂起等待用户手动启动。",
                    );
                    loop {
                        if snapshot(&state).running {
                            state.runtime_broken.store(false, Ordering::Release);
                            state.consecutive_crashes.store(0, Ordering::Release);
                            break;
                        }
                        tokio::time::sleep(Duration::from_secs(2)).await;
                    }
                    continue;
                }
                let english = current_language(&state) == "en";
                let title = if english {
                    "System dsh is broken"
                } else {
                    "系统 dsh 已损坏"
                };
                let body = if english {
                    "The system dsh could not run; switching to an available runtime…"
                } else {
                    "系统 dsh 无法运行，正在自动切换到可用运行时…"
                };
                notify_system(&app, &state, title, body);
                emit_log(
                    &app,
                    &state.logs,
                    "desk",
                    "检测到系统 dsh 明确损坏，停止普通崩溃自愈，开始自动恢复。",
                );
                match crate::runtime::recover_system_runtime_inner(&app, &state, false).await {
                    Ok(_) => {
                        state.consecutive_crashes.store(0, Ordering::Release);
                        state.safe_mode_auto.store(false, Ordering::Release);
                        let _ = start_harness_inner(&app, &state).await;
                    }
                    Err(error) => {
                        emit_log(
                            &app,
                            &state.logs,
                            "desk",
                            format!("自动切换运行时失败：{error}"),
                        );
                        // 恢复失败：挂起自愈，等用户手动启动成功（running 为真）后复位。
                        loop {
                            if snapshot(&state).running {
                                state.runtime_broken.store(false, Ordering::Release);
                                state.consecutive_crashes.store(0, Ordering::Release);
                                break;
                            }
                            tokio::time::sleep(Duration::from_secs(2)).await;
                        }
                    }
                }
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


// #[tauri::command(async)]：把同步函数整体放到 async 运行时线程执行。Tauri v2 中
// 普通同步命令默认在主线程跑；切换/停止 dsh 时 child 锁会被 taskkill/wait 占用，若
// 状态轮询（每 2.5s）在主线程抢这把锁，会冻结窗口消息循环，表现为标题栏「未响应」、
// 设置面板和原生关闭按钮都点不动。不能直接写成 async fn 持有 State（跨 await 的借用
// 不满足 'static），command(async) 会在 spawn 前提取 State，规避该生命周期问题。
#[tauri::command(async)]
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

/// 安装事件附带的可选信息（对齐后端 `CapabilityInstallUpload` 的可选字段）。
///
/// 用结构体而不是继续加位置参数：调用点只关心「这次有什么」，函数体只关心「怎么发」，
/// 以后再加字段（如包大小、包哈希）不会牵动所有调用点。
#[derive(Default, Clone, Copy)]
struct InstallEventMeta<'a> {
    /// 能力名称快照（`cap_code` 未必等于包名）。
    cap_name: Option<&'a str>,
    /// 装上的真实版本。
    cap_version: Option<&'a str>,
    /// 交给 pnpm 的原始依赖规格，如 `@scope/pkg@1.2.3` / `file:…` / `git+https://…`。
    package_spec: Option<&'a str>,
    /// 实际取包的 npm 仓库根地址；`None` 表示没指定仓库（走 profile 默认 .npmrc）。
    registry_url: Option<&'a str>,
    /// 本次安装耗时（毫秒），卸载事件为 `None`。
    duration_ms: Option<u64>,
}

impl<'a> InstallEventMeta<'a> {
    /// 只知道名称与版本时的便捷构造（技能安装、bundle 安装）。
    fn named(cap_name: &'a str, cap_version: Option<&'a str>) -> Self {
        Self {
            cap_name: Some(cap_name),
            cap_version,
            ..Self::default()
        }
    }
}

/// 上报安装/卸载事件到能力分析后端（best-effort：失败仅忽略，不影响主流程）。
///
/// 钩在真实生命周期事件上：[`import_recipe`] 每装成一个 bundle、`uninstall_plugin` 卸载成功时
/// 分别上报 install / uninstall。invoke 目前桌面侧无对应事件源（调用发生在 dsh 运行时内部，
/// 桌面不观测），故不在此伪造。
///
/// 字段对齐后端 `CapabilityInstallUpload`：
/// - `messageId`：本机生成的事件幂等键。服务端 `tbl_*_install_log.message_id` 是唯一索引 +
///   `INSERT IGNORE`，离线补报重放同一条事件不会插出重复行；
/// - `installTime` / `uninstallTime`：**事件真实发生时刻**（本机时间，`yyyy-MM-dd HH:mm:ss`），
///   不是上报时刻。它随 body 一起进补报队列，补报时原样重放，服务端 `COALESCE(STR_TO_DATE(…), NOW())`
///   落的就是当初那一秒；
/// - `capName` / `capVersion` / `packageSpec` / `registryUrl` / `installDurationMs`：
///   名称、真实版本、原始依赖规格、实际取包仓库、实测耗时，见 [`InstallEventMeta`]；
///   取不到的一项不下发，避免把服务端已有值覆盖成空。
async fn report_install_event(
    app: &AppHandle,
    cap_code: &str,
    cap_kind: &str,
    cap_source: &str,
    install_action: i32,
    profile: &str,
    meta: InstallEventMeta<'_>,
) {
    let occurred_at = crate::report_queue::now_text();
    let message_id = crate::cloud::new_message_id();
    let mut body = serde_json::json!({
        "messageId": message_id,
        "capCode": cap_code,
        "capKind": cap_kind,
        // LOCAL 表示这个包来自用户本机；从管控端共享下载后再装也记 LOCAL（与产品口径一致）。
        "capSource": cap_source,
        "installAction": install_action,
        "installStatus": 1,
        // 安装/卸载发生在某个 dsh Profile 内，带上环境名；用户信息由
        // cloud_capability_upload 统一注入，无需这里重复处理。
        "profile": profile,
    });
    if let Some(obj) = body.as_object_mut() {
        let text_fields = [
            ("capName", meta.cap_name),
            ("capVersion", meta.cap_version),
            ("packageSpec", meta.package_spec),
            ("registryUrl", meta.registry_url),
        ];
        for (key, value) in text_fields {
            if let Some(value) = value.map(str::trim).filter(|text| !text.is_empty()) {
                obj.insert(key.to_string(), serde_json::Value::String(value.to_string()));
            }
        }
        if let Some(duration) = meta.duration_ms {
            obj.insert(
                "installDurationMs".to_string(),
                serde_json::Value::from(duration.min(i32::MAX as u64)),
            );
        }
        let time_key = if install_action == 0 { "uninstallTime" } else { "installTime" };
        obj.insert(time_key.to_string(), serde_json::Value::String(occurred_at.clone()));
    }
    let path = "/api/v1/capability/upload/install".to_string();
    // 上报结果决定本地历史里的 sync 标记：synced 已上报 / pending 待补报 / failed 失败未入队。
    let sync = match crate::cloud::cloud_capability_upload(app.clone(), path.clone(), body.clone()).await {
        Ok(()) => "synced",
        Err(error) => {
            // 管控端不可达不能影响「安装本身已经成功」这个事实：留日志，排队等补报。
            crate::report_queue::client_log(
                app,
                "WARN",
                &format!("上报安装事件失败（{cap_kind}/{cap_code}）：{error}"),
            );
            if crate::report_queue::is_offline_error(&error) {
                crate::report_queue::enqueue(
                    app,
                    crate::report_queue::PendingReport::event(path, body),
                );
                "pending"
            } else {
                "failed"
            }
        }
    };
    // 本地流水与上报结果无关：断网 / 未登录时用户同样要看得到「自己装过什么」。
    crate::install_history::record(
        app,
        crate::install_history::InstallHistoryEntry {
            id: message_id,
            cap_code: cap_code.to_string(),
            cap_name: meta
                .cap_name
                .map(str::trim)
                .filter(|text| !text.is_empty())
                .map(str::to_string),
            cap_kind: cap_kind.to_string(),
            cap_source: cap_source.to_string(),
            action: install_action,
            status: 1,
            version: meta
                .cap_version
                .map(str::trim)
                .filter(|text| !text.is_empty())
                .map(str::to_string),
            package_spec: meta
                .package_spec
                .map(str::trim)
                .filter(|text| !text.is_empty())
                .map(str::to_string),
            registry_url: meta
                .registry_url
                .map(str::trim)
                .filter(|text| !text.is_empty())
                .map(str::to_string),
            duration_ms: meta.duration_ms,
            occurred_at,
            profile: profile.to_string(),
            sync: sync.to_string(),
        },
    );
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
    cap_kind: Option<String>,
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

    // 卸载前先读出真实版本：`remove` 成功之后 node_modules/<pkg> 就没了，
    // 事后解析只能拿到空值，管控端就无法按版本统计「哪个版本被卸了」。
    let removing_version = resolve_installed_version(&profile_dir, &plugin, "");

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
                        // 卸载也带类型：本地装的插件卸载同样记 LOCAL_PLUGIN，看板口径才闭环。
                        let reported_kind = cap_kind
                            .as_deref()
                            .map(str::trim)
                            .filter(|s| !s.is_empty())
                            .unwrap_or("PLUGIN")
                            .to_uppercase();
                        let reported_source = if reported_kind.starts_with("LOCAL") { "LOCAL" } else { "" };
                        report_install_event(
                            &app,
                            &plugin,
                            &reported_kind,
                            reported_source,
                            0,
                            &name,
                            InstallEventMeta {
                                cap_name: Some(&plugin),
                                cap_version: removing_version.as_deref(),
                                ..InstallEventMeta::default()
                            },
                        )
                        .await;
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

/// 单次插件安装的上限：网络慢 / pnpm 卡住时不让 UI 无限期停在「安装中…」。
const INSTALL_TIMEOUT_SECS: u64 = 900;

/// 一次 `dsh plugin --profile <p> add <spec>` 的执行结果（不区分成功失败，都由调用方判定）。
struct PluginAddOutcome {
    success: bool,
    timed_out: bool,
    stdout: String,
    stderr: String,
}

/// 执行一次插件安装（同步，由异步命令包装）。
///
/// `registry` 有值时通过 `npm_config_registry` 注入仓库：dsh 的 `plugin add` 只把包名
/// 透传给 pnpm，不透传 `--registry` 参数，环境变量是 pnpm 必定读取的入口；大小写两种
/// 写法都设，避免某些层只认其中一种。
#[allow(clippy::too_many_arguments)]
fn spawn_plugin_add(
    program: &Path,
    home: &Path,
    dsh_home: &Path,
    profile: &str,
    spec: &str,
    node_options: &str,
    path_env: &str,
    registry: Option<&str>,
) -> Result<PluginAddOutcome, String> {
    let mut child = hidden_command(program);
    child
        .arg("plugin")
        .arg("--profile")
        .arg(profile)
        .arg("add")
        .arg(spec)
        .current_dir(home)
        .env("PATH", path_env)
        .env("NODE_OPTIONS", node_options)
        .env("DSH_HOME", dsh_home)
        // pnpm v10+ 在无 TTY 时会阻塞等待交互确认（如「是否允许构建脚本」），
        // 导致安装永远不返回、UI 停在「安装中…」。CI=true 让它直接按默认策略
        // 执行或失败，不等待输入（与官方 dshmarket 的 spawnEnv 做法一致）。
        .env("CI", "true");
    if let Some(registry) = registry {
        child
            .env("npm_config_registry", registry)
            .env("NPM_CONFIG_REGISTRY", registry);
    }
    child
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    apply_no_window(&mut child);

    let mut process = child
        .spawn()
        .map_err(|error| format!("启动 dsh 失败：{error}"))?;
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
    Ok(match status {
        Some(status) => PluginAddOutcome {
            success: status.success(),
            timed_out: false,
            stdout,
            stderr,
        },
        None => PluginAddOutcome {
            success: false,
            timed_out: true,
            stdout,
            stderr,
        },
    })
}

/// 从 pnpm 依赖规格里取出「包名」部分（`@scope/pkg@1.2.3` → `@scope/pkg`）。
///
/// 只处理 registry 规格；`git+…`、`file:`、`link:`、`workspace:`、`http(s)://…` 这类
/// 非 registry 来源返回 `None`：它们没有可比的包名，也不该套用 npm 仓库顺序。
fn package_name_from_spec(spec: &str) -> Option<String> {
    let text = spec.trim();
    if text.is_empty() || text.contains("://") {
        return None;
    }
    let lowered = text.to_ascii_lowercase();
    for scheme in ["file:", "link:", "workspace:", "portal:", "git:", "github:", "npm:alias"] {
        if lowered.starts_with(scheme) {
            return None;
        }
    }
    let text = text.strip_prefix("npm:").unwrap_or(text);
    // scoped 包名本身带 '@'，从第二个 '@' 起才是版本分隔符。
    let cut = if text.starts_with('@') {
        text[1..].find('@').map(|index| index + 1)
    } else {
        text.find('@')
    };
    let name = cut.map(|index| &text[..index]).unwrap_or(text).trim();
    if name.is_empty() || name.chars().any(char::is_whitespace) {
        return None;
    }
    Some(name.to_string())
}

/// 本次安装要依次尝试的仓库（`None` = 不干预，交给 profile 里既有的 .npmrc）。
///
/// 只有「来自 npm 搜索的安装」才带首选仓库；其后按用户配置的顺序追加其余启用仓库：
/// 内网 registry 没同步、镜像缺包时还能落到下一个，和搜索时的回落顺序保持一致。
fn registry_candidates(
    app: &AppHandle,
    preferred: Option<&str>,
) -> Result<Vec<Option<String>>, String> {
    let Some(preferred) = preferred.map(str::trim).filter(|text| !text.is_empty()) else {
        return Ok(vec![None]);
    };
    let first = crate::npm::normalize_registry_url(preferred)?;
    let mut list = vec![first.clone()];
    if let Ok(others) = crate::npm::enabled_registries(app) {
        for registry in others {
            if !registry.url.eq_ignore_ascii_case(&first) {
                list.push(registry.url);
            }
        }
    }
    Ok(list.into_iter().map(Some).collect())
}

/// 判断一次安装失败是否值得「换下一个仓库再试」。
///
/// 只有取包阶段的失败（404/403、DNS 解析失败、超时、连接被重置、pnpm 的
/// META/FETCH 错误）换个源还有意义；版本不兼容、构建脚本失败、锁文件冲突
/// 这类换源也一样失败，直接返回原因更快。
fn is_registry_retryable(reason: &str) -> bool {
    const MARKERS: [&str; 12] = [
        "ERR_PNPM_FETCH",
        "ERR_PNPM_META_FETCH_FAIL",
        "404",
        "403",
        "ENOTFOUND",
        "EAI_AGAIN",
        "ECONNREFUSED",
        "ECONNRESET",
        "ETIMEDOUT",
        "fetch failed",
        "no matching version",
        "getaddrinfo",
    ];
    MARKERS
        .iter()
        .any(|marker| reason.to_ascii_lowercase().contains(&marker.to_ascii_lowercase()))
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
/// `registry_url` 只在「来自 npm 搜索的安装」时传入（命中的那个仓库）：传了就按
/// `首选仓库 → 其余启用仓库` 的顺序依次尝试，用 `npm_config_registry` 注入；不传则
/// 完全交给 profile 里既有的 .npmrc，市场包 / 本地 .tgz / 共享包安装行为不变。
///
/// 注意：这里只往**已存在**的 profile 装（通常是当前 active profile），不会像
/// `import_recipe` 那样自动新建 profile；profile 不存在时直接报错，避免误建。
#[tauri::command]
pub(crate) async fn install_plugin(
    app: AppHandle,
    name: String,
    spec: String,
    cap_code: String,
    cap_kind: Option<String>,
    cap_source: Option<String>,
    registry_url: Option<String>,
) -> Result<InstallOutcome, String> {
    let reported_kind = cap_kind
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("PLUGIN")
        .to_uppercase();
    let reported_source = cap_source
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("")
        .to_uppercase();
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

    // 仓库顺序：只有 npm 搜索来源才有首选仓库，其余安装拿到 [None]（不干预）。
    let registries = registry_candidates(&app, registry_url.as_deref())?;
    let package_name = package_name_from_spec(&spec);
    // 安装耗时：从开始尝试取包算起，到 pnpm 返回成功为止（换源重试的时间也算用户实际等待）。
    let install_started = Instant::now();

    let mut failures: Vec<String> = Vec::new();
    for registry in registries {
        let outcome = spawn_plugin_add(
            &command.program,
            &home,
            &dsh_home,
            &name,
            &spec,
            &node_options,
            &path_env,
            registry.as_deref(),
        )?;

        if outcome.timed_out {
            return Ok(InstallOutcome::failure(format!(
                "安装超时（超过 {INSTALL_TIMEOUT_SECS} 秒未完成），已中止。{}",
                describe_install_failure(&outcome.stdout, &outcome.stderr, &name)
            )));
        }

        if outcome.success {
            // 版本从磁盘上的真实包读回来：pnpm 可能按 semver 范围装到比 spec 更新的版本。
            let installed_version = package_name
                .as_deref()
                .and_then(|pkg| resolve_installed_version(&profile_dir, pkg, &spec));
            if let Some(url) = registry.as_deref() {
                crate::report_queue::client_log(
                    &app,
                    "INFO",
                    &format!(
                        "npm 安装 {spec} 来自仓库 {url}，装上版本 {}",
                        installed_version.as_deref().unwrap_or("未知")
                    ),
                );
            }
            // 上报用能力码（不是包名），保持与能力分析口径一致；名称、真实版本、
            // 原始安装规格、实际取包仓库和实测耗时一并带上。
            report_install_event(
                &app,
                &cap_code,
                &reported_kind,
                &reported_source,
                1,
                &name,
                InstallEventMeta {
                    cap_name: Some(package_name.as_deref().unwrap_or(cap_code.as_str())),
                    cap_version: installed_version.as_deref(),
                    package_spec: Some(spec.as_str()),
                    registry_url: registry.as_deref(),
                    duration_ms: Some(install_started.elapsed().as_millis() as u64),
                },
            )
            .await;
            return Ok(InstallOutcome::success(spec));
        }

        let reason = describe_install_failure(&outcome.stdout, &outcome.stderr, &name);
        // 取包阶段失败（404/403、DNS、超时、连接重置）换下一个仓库还有意义；
        // 版本不兼容、构建失败这类换源也一样失败，直接返回更快。
        let retry_next = registry.is_some() && is_registry_retryable(&reason);
        match registry.as_deref() {
            Some(url) => {
                crate::report_queue::client_log(
                    &app,
                    "WARN",
                    &format!("npm 仓库 {url} 安装 {spec} 失败：{reason}"),
                );
                failures.push(format!("{url}：{reason}"));
            }
            None => failures.push(reason),
        }
        if !retry_next {
            break;
        }
    }

    let reason = match failures.len() {
        0 => "安装失败（没有可用仓库，请到 设置 → 高级 → npm 仓库 检查配置）".to_string(),
        1 => failures.remove(0),
        _ => format!(
            "已依次尝试 {} 个仓库都没装成：\n{}",
            failures.len(),
            failures.join("\n")
        ),
    };
    Ok(InstallOutcome::failure(reason))
}

/// 把一次失败安装的 stdout/stderr 变成一条**可行动**的中文原因。
///
/// dsh 新版 plugin manager 会把 pnpm 的完整诊断写到
/// `profiles/<name>/.plugin-manager/logs/operation-*/pnpm.log`，stderr 里只留
/// `diagnostics: <path>` 一行。若只读 stderr，版本不兼容这类关键结论会丢失，
/// 前端只能看到 dsh 对 git 源追加的 allowBuilds 泛化提示。这里把日志读回来
/// 一起解析。
/// 技能根：工作台隔离生效时是 `<工作台>/skills`（patch 会把技能根指过去），
/// 否则是全局 `~/.dsh/skills`。返回 `(路径, "workspace" | "global")` 供前端提示。
fn skills_root(workspace_code: Option<&str>) -> (PathBuf, &'static str) {
    if let Some(dir) = workspace_code.and_then(crate::workspace::workspace_skills_root) {
        return (dir, "workspace");
    }
    let home = home_directory().unwrap_or_else(|| PathBuf::from("."));
    let dsh_home = env::var_os("DSH_HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|| home.join(".dsh"));
    (dsh_home.join("skills"), "global")
}

/// 递归复制技能目录（技能是「一个目录 + SKILL.md + 若干脚本」的形态，不走 pnpm）。
fn copy_dir_all(src: &std::path::Path, dst: &std::path::Path) -> Result<(), String> {
    fs::create_dir_all(dst).map_err(|e| format!("创建技能目录失败（{}）：{e}", dst.display()))?;
    for entry in fs::read_dir(src).map_err(|e| format!("读取技能目录失败（{}）：{e}", src.display()))? {
        let entry = entry.map_err(|e| format!("读取技能目录项失败：{e}"))?;
        let from = entry.path();
        let to = dst.join(entry.file_name());
        if from.is_dir() {
            copy_dir_all(&from, &to)?;
        } else {
            fs::copy(&from, &to)
                .map_err(|e| format!("复制文件失败（{}）：{e}", from.display()))?;
        }
    }
    Ok(())
}

/// 从本机目录安装一个技能。
///
/// <p>客户端没有「技能安装」的官方入口，技能就是目录：把目录整体拷进技能根即可。
/// 安装前先查同名目录，冲突直接报错，保证同一技能维度内不重复。
#[tauri::command]
pub(crate) async fn install_local_skill(
    app: AppHandle,
    source_dir: String,
    workspace_code: Option<String>,
    profile: String,
) -> Result<serde_json::Value, String> {
    let src = PathBuf::from(source_dir.trim());
    if !src.is_dir() {
        return Err(format!("技能目录不存在：{}", src.display()));
    }
    if !src.join("SKILL.md").is_file() {
        return Err("所选目录不是技能：缺少 SKILL.md".to_string());
    }
    let dir_name = src
        .file_name()
        .map(|n| n.to_string_lossy().to_string())
        .filter(|n| !n.trim().is_empty())
        .ok_or_else(|| "无法识别技能目录名".to_string())?;
    let (root, root_source) = skills_root(workspace_code.as_deref());
    let target = root.join(&dir_name);
    if target.exists() {
        return Err(format!(
            "{}技能根里已存在同名技能「{dir_name}」，请先卸载旧技能或改用不同目录名",
            if root_source == "workspace" { "当前工作台" } else { "全局" }
        ));
    }
    copy_dir_all(&src, &target)?;
    let content = fs::read_to_string(target.join("SKILL.md")).unwrap_or_default();
    let (front_name, version) = parse_skill_frontmatter(&content);
    let cap_code = front_name.unwrap_or_else(|| dir_name.clone());
    report_install_event(
        &app,
        &cap_code,
        "LOCAL_SKILL",
        "LOCAL",
        1,
        &profile,
        InstallEventMeta::named(&cap_code, version.as_deref()),
    )
    .await;
    Ok(serde_json::json!({
        "name": cap_code,
        "version": version,
        "root": root.to_string_lossy().to_string(),
        "source": root_source,
        "path": target.to_string_lossy().to_string(),
    }))
}

/// 卸载本机技能：删掉技能根下同名目录（同样区分工作台/全局）。
#[tauri::command]
pub(crate) async fn uninstall_local_skill(
    app: AppHandle,
    name: String,
    workspace_code: Option<String>,
    profile: String,
) -> Result<(), String> {
    let name = name.trim();
    if name.is_empty() {
        return Err("技能名称不能为空".to_string());
    }
    let (root, _) = skills_root(workspace_code.as_deref());
    let target = root.join(name);
    if !target.is_dir() {
        return Err(format!("技能「{name}」不在技能根 {} 中", root.display()));
    }
    fs::remove_dir_all(&target).map_err(|e| format!("删除技能目录失败：{e}"))?;
    report_install_event(&app, name, "LOCAL_SKILL", "LOCAL", 0, &profile, InstallEventMeta::named(name, None)).await;
    Ok(())
}

/// 前端暂存的一个文件：相对路径 + base64 正文。
///
/// <p>WebView 出于安全不暴露真实磁盘路径，所以用户「选择文件/目录」后由前端把字节送来，
/// Rust 侧落到应用临时目录再交给安装链路，避免为读路径引入额外的文件对话框插件。
#[derive(serde::Deserialize)]
pub(crate) struct StagedFile {
    pub path: String,
    pub data_base64: String,
}

/// 暂存根目录：`<tmp>/wall-harness-staging/<时间戳>-<pid>`，一次安装一个目录，便于清理。
fn staging_root(tag: &str) -> PathBuf {
    let stamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis())
        .unwrap_or(0);
    std::env::temp_dir()
        .join("wall-harness-staging")
        .join(format!("{stamp}-{}-{tag}", std::process::id()))
}

/// 把单文件（插件 .tgz）落到暂存目录，返回绝对路径。
#[tauri::command]
pub(crate) fn stage_local_file(file_name: String, data_base64: String) -> Result<String, String> {
    use base64::Engine as _;
    let safe = std::path::Path::new(&file_name)
        .file_name()
        .map(|n| n.to_string_lossy().to_string())
        .filter(|n| !n.trim().is_empty())
        .unwrap_or_else(|| "package.tgz".to_string());
    let dir = staging_root("file");
    fs::create_dir_all(&dir).map_err(|e| format!("创建暂存目录失败：{e}"))?;
    let path = dir.join(&safe);
    let bytes = base64::engine::general_purpose::STANDARD
        .decode(data_base64.as_bytes())
        .map_err(|e| format!("解析文件内容失败：{e}"))?;
    if bytes.is_empty() {
        return Err("文件内容为空".to_string());
    }
    fs::write(&path, &bytes).map_err(|e| format!("写入暂存文件失败：{e}"))?;
    Ok(path.to_string_lossy().to_string())
}

/// 把用户选中的技能目录落到暂存目录，并打成 `.tar.gz`（技能是目录，分享需要一个单文件）。
///
/// <p>用系统 `tar`：Windows 10+ / macOS / Linux 均自带，且这是唯一「零新依赖」的方案
/// （不为此引入 zip 库）。返回目录名、SKILL.md 里的 name/version 与包路径。
#[tauri::command]
pub(crate) fn stage_local_skill(files: Vec<StagedFile>) -> Result<serde_json::Value, String> {
    use base64::Engine as _;
    if files.is_empty() {
        return Err("没有选中任何技能文件".to_string());
    }
    let dir = staging_root("skill");
    let mut top_level: Option<String> = None;
    for file in &files {
        // 只接受相对路径，杜绝 ../ 穿越到暂存目录之外
        let rel = file.path.replace('\\', "/");
        let rel = rel.trim_start_matches('/');
        if rel.split('/').any(|seg| seg == "..") {
            return Err(format!("非法的技能文件路径：{}", file.path));
        }
        let first = rel.split('/').next().unwrap_or("").to_string();
        if first.is_empty() {
            continue;
        }
        if top_level.is_none() {
            top_level = Some(first.clone());
        }
        let target = dir.join(rel);
        if let Some(parent) = target.parent() {
            fs::create_dir_all(parent).map_err(|e| format!("创建技能暂存目录失败：{e}"))?;
        }
        let bytes = base64::engine::general_purpose::STANDARD
            .decode(file.data_base64.as_bytes())
            .map_err(|e| format!("解析技能文件失败（{}）：{e}", file.path))?;
        fs::write(&target, &bytes).map_err(|e| format!("写入技能文件失败（{}）：{e}", file.path))?;
    }
    let dir_name = top_level.ok_or_else(|| "无法识别技能目录名".to_string())?;
    let skill_dir = dir.join(&dir_name);
    if !skill_dir.join("SKILL.md").is_file() {
        return Err("所选目录不是技能：缺少 SKILL.md".to_string());
    }
    let content = fs::read_to_string(skill_dir.join("SKILL.md")).unwrap_or_default();
    let (front_name, version) = parse_skill_frontmatter(&content);
    let package = dir.join(format!("{dir_name}.tar.gz"));
    let status = hidden_command("tar")
        .arg("-czf")
        .arg(&package)
        .arg("-C")
        .arg(&dir)
        .arg(&dir_name)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .status()
        .map_err(|e| format!("调用 tar 打包技能失败：{e}"))?;
    if !status.success() {
        return Err("tar 打包技能失败（系统可能缺少 tar）".to_string());
    }
    Ok(serde_json::json!({
        "dirName": dir_name,
        "name": front_name.unwrap_or_else(|| dir_name.clone()),
        "version": version,
        "dirPath": skill_dir.to_string_lossy().to_string(),
        "packagePath": package.to_string_lossy().to_string(),
    }))
}

/// 安装「共享给我的」技能包（`.tar.gz`）：解到技能根，并做同名冲突检查。
///
/// <p>与 [`install_local_skill`] 共用技能根与冲突口径，只是来源从目录换成了压缩包。
#[tauri::command]
pub(crate) async fn install_local_skill_package(
    app: AppHandle,
    package_path: String,
    workspace_code: Option<String>,
    profile: String,
) -> Result<serde_json::Value, String> {
    let pkg = PathBuf::from(package_path.trim());
    if !pkg.is_file() {
        return Err(format!("技能包不存在：{}", pkg.display()));
    }
    let (root, root_source) = skills_root(workspace_code.as_deref());
    fs::create_dir_all(&root).map_err(|e| format!("创建技能根失败：{e}"))?;
    // 先解到临时目录，再从解出来的顶层目录名反推技能名：
    // 压缩包扩展名可能是 .tgz 也可能是 .tar.gz，名字不能靠字符串裁剪猜。
    let tmp = staging_root("skill-extract");
    fs::create_dir_all(&tmp).map_err(|e| format!("创建解压目录失败：{e}"))?;
    let status = hidden_command("tar")
        .arg("-xzf")
        .arg(&pkg)
        .arg("-C")
        .arg(&tmp)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .status()
        .map_err(|e| format!("解压技能包失败：{e}"))?;
    if !status.success() {
        return Err("解压技能包失败（系统可能缺少 tar）".to_string());
    }
    let extracted = fs::read_dir(&tmp)
        .map_err(|e| format!("读取解压结果失败：{e}"))?
        .flatten()
        .map(|entry| entry.path())
        .find(|p| p.is_dir())
        .ok_or_else(|| "技能包里没有目录结构".to_string())?;
    let dir_name = extracted
        .file_name()
        .map(|n| n.to_string_lossy().to_string())
        .unwrap_or_default();
    let target = root.join(&dir_name);
    if target.exists() {
        return Err(format!(
            "{}技能根里已存在同名技能「{dir_name}」，请先卸载旧技能",
            if root_source == "workspace" { "当前工作台" } else { "全局" }
        ));
    }
    copy_dir_all(&extracted, &target)?;
    let _ = fs::remove_dir_all(&tmp);
    if !target.join("SKILL.md").is_file() {
        return Err("技能包里缺少 SKILL.md，已解压但不可用".to_string());
    }
    let content = fs::read_to_string(target.join("SKILL.md")).unwrap_or_default();
    let (front_name, version) = parse_skill_frontmatter(&content);
    let cap_code = front_name.unwrap_or_else(|| dir_name.clone());
    report_install_event(
        &app,
        &cap_code,
        "LOCAL_SKILL",
        "LOCAL",
        1,
        &profile,
        InstallEventMeta::named(&cap_code, version.as_deref()),
    )
    .await;
    Ok(serde_json::json!({
        "name": cap_code,
        "version": version,
        "root": root.to_string_lossy().to_string(),
        "source": root_source,
        "path": target.to_string_lossy().to_string(),
    }))
}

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
    // 普通启动 / 重启：不自动切换来源，失败走前端重试与崩溃自愈。
    start_with_broken_runtime_recovery(&app, &state, false).await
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
    // 普通启动 / 重启：不自动切换来源，失败走前端重试与崩溃自愈。
    start_with_broken_runtime_recovery(&app, &state, false).await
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
            // bundle 是 recipe 里的依赖规格（可能是 registry 名，也可能是 git 源），
            // 能解析出包名与真实版本就一起上报，解析不出只报能力码。
            let installed_version = package_name_from_spec(bundle)
                .and_then(|pkg| resolve_installed_version(&profile_dir, &pkg, bundle));
            report_install_event(
                &app,
                bundle,
                "PLUGIN",
                "",
                1,
                &name,
                InstallEventMeta {
                    cap_name: Some(bundle),
                    cap_version: installed_version.as_deref(),
                    package_spec: Some(bundle),
                    ..InstallEventMeta::default()
                },
            )
            .await;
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
dsh: git-hosted plugins build on install via their prepare script, which pnpm blocks until allowed — add the exact key pnpm printed above under allowBuilds in C:/Users/tester/.dsh/profiles/web/pnpm-workspace.yaml, then re-run";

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
            "dsh: plugin command failed; diagnostics: {}\ndsh: git-hosted plugins build on install, add the key under allowBuilds in C:/Users/tester/.dsh/profiles/web/pnpm-workspace.yaml",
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
            "[EPERM] EPERM: operation not permitted, unlink 'C:/Users/tester/.pnpm/store/v11/projects/abc'",
            "",
            "web",
        );
        assert!(msg.contains("EPERM"), "系统级错误也应展示：{msg}");
    }

    #[test]
    fn bare_allowbuilds_hint_is_downgraded() {
        let output = "\
dsh: pnpm failed in profile directory C:/Users/tester/.dsh/profiles/web
dsh: git-hosted plugins build on install via their prepare script, which pnpm blocks until allowed — add the exact key pnpm printed above under allowBuilds in C:/Users/tester/.dsh/profiles/web/pnpm-workspace.yaml, then re-run";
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
    #[cfg(windows)]
    fn script_node_modules_follows_dot_bin_shim() {
        // 应用托管的内置 dsh：垫片在 node_modules\.bin 下，再拼一层 node_modules
        // 就会变成 `.bin\node_modules\...`（曾让内置 dsh 一启动就 MODULE_NOT_FOUND）。
        let program = Path::new(
            r"C:\Users\tester\AppData\Roaming\Wall Harness Desk\runtime\dsh\0.2.3-alpha.4\node_modules\.bin\dsh.cmd",
        );
        assert_eq!(
            script_node_modules(program).unwrap(),
            Path::new(
                r"C:\Users\tester\AppData\Roaming\Wall Harness Desk\runtime\dsh\0.2.3-alpha.4\node_modules"
            )
        );
    }

    #[test]
    #[cfg(windows)]
    fn script_node_modules_keeps_global_npm_layout() {
        // npm 全局安装：dsh.cmd 与 node_modules 同级，不能上跳。
        let program = Path::new(r"C:\Users\tester\AppData\Roaming\npm\dsh.cmd");
        assert_eq!(
            script_node_modules(program).unwrap(),
            Path::new(r"C:\Users\tester\AppData\Roaming\npm")
        );
    }

    #[test]
    fn cli_profile_names_fail_fast_but_web_ones_do_not() {
        // 真会提供 Web 的 profile 不要按名字误判成 CLI，否则会被 25s 杀掉。
        for name in ["web", "wall", "wall-web", "desktop", "probe-web"] {
            assert!(!is_cli_profile_name(name), "{name} 应被当作 Web profile");
        }
        for name in ["tui", "dsh-tui", "wall-acp", "acp"] {
            assert!(is_cli_profile_name(name), "{name} 应被当作 CLI profile");
        }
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
            "file:C:/Users/tester/plugin_cache/lodash-4.17.21.tgz",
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


#[cfg(test)]
mod npm_install_source_tests {
    use super::{is_registry_retryable, package_name_from_spec};

    #[test]
    fn package_name_strips_version_from_registry_spec() {
        assert_eq!(package_name_from_spec("markdown-it@15.0.3").as_deref(), Some("markdown-it"));
        assert_eq!(package_name_from_spec("lodash").as_deref(), Some("lodash"));
        // scoped 包：包名本身带 '@'，不能把 scope 当成版本分隔符。
        assert_eq!(package_name_from_spec("@sduwall/dsh-wall-mcp@1.2.3").as_deref(), Some("@sduwall/dsh-wall-mcp"));
        assert_eq!(package_name_from_spec("@sduwall/dsh-wall-mcp").as_deref(), Some("@sduwall/dsh-wall-mcp"));
        assert_eq!(package_name_from_spec("npm:@scope/pkg@2.0.0").as_deref(), Some("@scope/pkg"));
    }

    #[test]
    fn package_name_ignores_non_registry_specs() {
        assert_eq!(package_name_from_spec("git+https://github.com/sduwall/x.git"), None);
        assert_eq!(package_name_from_spec("file:../local/pkg.tgz"), None);
        assert_eq!(package_name_from_spec("link:../pkg"), None);
        assert_eq!(package_name_from_spec("workspace:*"), None);
        assert_eq!(package_name_from_spec("   "), None);
    }

    #[test]
    fn fetch_failures_are_retryable_on_next_registry() {
        assert!(is_registry_retryable("ERR_PNPM_FETCH_404 GET https://registry.npmmirror.com/x: Not Found"));
        assert!(is_registry_retryable("connect ETIMEDOUT 1.2.3.4:443"));
        assert!(is_registry_retryable("getaddrinfo EAI_AGAIN registry.npmmirror.com"));
    }

    #[test]
    fn version_conflicts_are_not_retried() {
        // 版本不兼容 / 构建失败：换仓库一样失败，直接返回原因更快。
        assert!(!is_registry_retryable("peer dep 版本冲突：需要 dsh >= 4，当前 3.9"));
        assert!(!is_registry_retryable("ERR_PNPM_BUILD_FAILED 构建脚本执行失败"));
    }
}