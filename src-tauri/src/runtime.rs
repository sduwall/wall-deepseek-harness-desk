#![allow(unused_imports)] // 兄弟模块 glob 导入属有意设计，未用到的不产生告警
use crate::prelude::*;

use crate::config::*;
use crate::models::*;
use crate::net::*;
use crate::version::*;
use crate::util::*;
use crate::dsh::*;
use crate::update::*;
use crate::window::*;
use crate::platform::*;
use crate::tray::*;

/// 产品改名 / 更换 identifier 后，旧版本的 Node、内置 dsh 与 npm 缓存仍留在
/// 历史数据目录里。这里只读复用这些目录（不做整盘复制迁移，避免数百 MB 拷贝
/// 以及 dsh 运行中的文件锁），让升级后无需重新下载运行时。
fn historical_runtime_roots() -> Vec<PathBuf> {
    let mut roots = Vec::new();
    let Some(home) = home_directory() else {
        return roots;
    };
    let data_base = if cfg!(target_os = "macos") {
        home.join("Library/Application Support")
    } else if cfg!(windows) {
        env::var_os("APPDATA")
            .map(PathBuf::from)
            .unwrap_or_else(|| home.join("AppData/Roaming"))
    } else {
        home.join(".local/share")
    };
    // 顺序即优先级：更早的产品名在前。
    for legacy_name in ["DeepSeek Harness Desk", "Wall Harness Desk"] {
        roots.push(data_base.join(legacy_name).join("runtime"));
    }
    roots
}


pub(crate) fn application_runtime_root(app: &AppHandle) -> Option<PathBuf> {
    app.path()
        .app_data_dir()
        .ok()
        .map(|path| path.join("runtime"))
}


pub(crate) fn runtime_roots(app: Option<&AppHandle>) -> Vec<PathBuf> {
    let mut roots = Vec::new();
    for root in historical_runtime_roots() {
        push_unique(&mut roots, root);
    }
    if let Some(app) = app {
        if let Some(root) = application_runtime_root(app) {
            push_unique(&mut roots, root);
        }
    }
    roots
}


pub(crate) fn preferred_runtime_root(app: &AppHandle) -> PathBuf {
    let roots = runtime_roots(Some(app));
    roots
        .iter()
        .find(|root| root.exists())
        .cloned()
        .or_else(|| roots.first().cloned())
        .or_else(|| home_directory().map(|home| home.join(".wall-deepseek-harness-desk/runtime")))
        .unwrap_or_else(|| PathBuf::from("runtime"))
}


pub(crate) fn managed_node_bin_directories(app: Option<&AppHandle>) -> Vec<PathBuf> {
    let mut directories = Vec::new();
    for runtime_root in runtime_roots(app) {
        let runtime_node = runtime_root.join("node");
        if let Ok(versions) = fs::read_dir(runtime_node) {
            for version in versions.flatten() {
                let bin = if cfg!(windows) {
                    version.path()
                } else {
                    version.path().join("bin")
                };
                if bin.is_dir() {
                    directories.push(bin);
                }
            }
        }
    }
    directories
}


pub(crate) fn runtime_status_snapshot(app: &AppHandle, state: &HarnessState) -> RuntimeStatus {
    let command = dsh_command(app);
    let source = dsh_source(app, command.as_ref());
    let managed = source == RuntimeSource::Bundled;
    let node_version = detect_node_version(app, command.as_ref(), source);
    // 版本字段此时也应如实反映：bundled 用「当前选中的内置版本」（可能是用户锁定的旧版），
    // 非 bundled 用探测到的 dsh 版本 —— 绝不能拿内置已装版本顶替，否则选「系统 dsh」
    // 时会显示成内置那份的版本号。
    let active_bundled = active_managed_dsh_version(Some(app));
    let version = if managed {
        active_bundled.clone()
    } else {
        command.as_ref().and_then(|c| dsh_probe_version(&c.program))
    };
    RuntimeStatus {
        available: command.is_some(),
        version,
        node_version,
        source,
        managed,
        bundled_version: managed_dsh_version(Some(app)),
        active_dsh_version: active_bundled,
        // 兼容区间是编译期常量，随状态一起下发：设置页不必再为它单独发一次请求。
        bundled_compatible_line: Some(DSH_COMPATIBLE_LINE.to_string()),
        bundled_compatible_min: Some(DSH_COMPATIBLE_MIN.to_string()),
        runtime_root: preferred_runtime_root(app).to_string_lossy().into_owned(),
        logs_directory: logs_directory(app).to_string_lossy().into_owned(),
        path: command.map(|command| command.program.to_string_lossy().into_owned()),
        installing: state.runtime_installing.load(Ordering::Acquire),
        message: state
            .runtime_message
            .lock()
            .map(|message| message.clone())
            .unwrap_or_default(),
    }
}


/// 探测「当前生效」的 Node 版本，而不是返回内置目标版本常量。
///
/// - bundled dsh：跑托管 Node 的 `--version`（dsh 由它启动）；
/// - system / custom dsh：按 dsh 启动时的实际 PATH 顺序查找 node ——
///   Unix 上 dsh 是 `#!/usr/bin/env node` 的 shebang 脚本，实际解释它的 node
///   就来自这个 PATH（托管 node 排在系统 PATH 之前）；Windows 上 dsh.cmd 由
///   同目录的 node.exe 启动，同样落在该 PATH 的首项；
/// - 探测失败返回空字符串，前端显示「未知」，不谎报版本。
fn detect_node_version(app: &AppHandle, command: Option<&DshCommand>, source: RuntimeSource) -> String {
    let candidate = if source == RuntimeSource::Bundled {
        managed_node_root(Some(app)).map(|root| node_executable(&root))
    } else {
        command
            .and_then(|c| find_node_in_search_path(&process_path(&c.program, app)))
    };
    candidate
        .as_deref()
        .and_then(probe_node_version)
        .unwrap_or_default()
}


/// 按给定 PATH 顺序查找可用的 node 可执行文件。
fn find_node_in_search_path(search_path: &str) -> Option<PathBuf> {
    let names: &[&str] = if cfg!(windows) {
        &["node.exe", "node.cmd", "node"]
    } else {
        &["node"]
    };
    for directory in env::split_paths(search_path) {
        for name in names {
            let candidate = directory.join(name);
            if is_executable(&candidate) {
                return Some(candidate);
            }
        }
    }
    None
}


/// `node --version` 探测的最长等待。损坏的 node 垫片 / 杀软拦截可能让子进程
/// 不退出，不能让 `output()` 永久阻塞 runtime_status 命令线程；超时连同进程树回收。
const NODE_PROBE_TIMEOUT: Duration = Duration::from_secs(5);
/// 成功结果缓存时长：Node 版本很少变化，避免安装/切换/刷新状态时反复起子进程。
const NODE_PROBE_TTL_OK: Duration = Duration::from_secs(120);
/// 失败/超时结果缓存时长：短一些，用户修复 Node 后能较快重试，但不在坏路径上高频拉起。
const NODE_PROBE_TTL_FAIL: Duration = Duration::from_secs(20);

#[derive(Clone)]
struct NodeProbeCacheEntry {
    version: Option<String>,
    expires_at: std::time::Instant,
}

static NODE_PROBE_CACHE: std::sync::OnceLock<
    std::sync::Mutex<std::collections::HashMap<PathBuf, NodeProbeCacheEntry>>,
> = std::sync::OnceLock::new();

fn node_probe_cache(
) -> &'static std::sync::Mutex<std::collections::HashMap<PathBuf, NodeProbeCacheEntry>> {
    NODE_PROBE_CACHE.get_or_init(|| std::sync::Mutex::new(std::collections::HashMap::new()))
}

fn cached_node_probe(node: &Path) -> Option<Option<String>> {
    let key = normalize_path(node);
    let now = std::time::Instant::now();
    let mut cache = node_probe_cache().lock().ok()?;
    if let Some(entry) = cache.get(&key) {
        if entry.expires_at > now {
            return Some(entry.version.clone());
        }
        cache.remove(&key);
    }
    None
}

fn store_node_probe(node: &Path, version: Option<String>) {
    let key = normalize_path(node);
    let ttl = if version.is_some() {
        NODE_PROBE_TTL_OK
    } else {
        NODE_PROBE_TTL_FAIL
    };
    if let Ok(mut cache) = node_probe_cache().lock() {
        cache.insert(
            key,
            NodeProbeCacheEntry {
                version,
                expires_at: std::time::Instant::now() + ttl,
            },
        );
    }
}

/// 运行 `<node> --version`，解析形如 `v24.19.0` 的输出为 `24.19.0`。
/// 结果按可执行路径缓存（成功 120s / 失败 20s），超时或非零退出均返回 `None`。
fn probe_node_version(node: &Path) -> Option<String> {
    if let Some(cached) = cached_node_probe(node) {
        return cached;
    }
    let result = probe_node_version_uncached(node);
    store_node_probe(node, result.clone());
    result
}

fn probe_node_version_uncached(node: &Path) -> Option<String> {
    let mut command = hidden_command(node);
    command.arg("--version");
    apply_no_window(&mut command);
    command
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped());

    // 与 dsh 版本探测一致：独立线程排空管道避免写满死锁，主线程 try_wait 轮询，
    // 超时直接回收进程树，不依赖会在本机崩溃的 taskkill。
    let mut child = match command.spawn() {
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

    let deadline = std::time::Instant::now() + NODE_PROBE_TIMEOUT;
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) => {
                if std::time::Instant::now() >= deadline {
                    crate::winproc::kill_process_tree(pid);
                    let _ = child.kill();
                    let _ = child.wait();
                    let _ = stdout_handle.join();
                    let _ = stderr_handle.join();
                    return None;
                }
                std::thread::sleep(std::time::Duration::from_millis(20));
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
    let text = String::from_utf8_lossy(&stdout_bytes);
    let token = text.split_whitespace().next()?;
    let version = token.trim_start_matches(['v', 'V']);
    if is_safe_package_version(version) {
        Some(version.to_string())
    } else {
        None
    }
}


pub(crate) fn emit_runtime_progress(
    app: &AppHandle,
    state: &HarnessState,
    message: impl Into<String>,
    fraction: Option<f64>,
    done: bool,
    error: Option<String>,
) {
    let message = message.into();
    if let Ok(mut current) = state.runtime_message.lock() {
        *current = message.clone();
    }
    let _ = app.emit(
        "runtime-progress",
        RuntimeProgress {
            message,
            fraction,
            done,
            error,
        },
    );
}


pub(crate) struct NodeDistribution {
    pub(crate) archive_name: String,
    pub(crate) extracted_directory: String,
}


pub(crate) fn node_distribution() -> Result<NodeDistribution, String> {
    #[cfg(target_os = "macos")]
    let platform = "darwin";
    #[cfg(target_os = "linux")]
    let platform = "linux";
    #[cfg(target_os = "windows")]
    let platform = "win";
    #[cfg(not(any(target_os = "macos", target_os = "linux", target_os = "windows")))]
    return Err("当前系统暂不支持自动安装 Node.js 运行时。".to_string());

    let architecture = match env::consts::ARCH {
        "aarch64" => "arm64",
        "x86_64" => "x64",
        "x86" => "x86",
        other => return Err(format!("当前 CPU 架构不支持自动安装 Node.js：{other}")),
    };

    let extension = if cfg!(target_os = "windows") {
        "zip"
    } else if cfg!(target_os = "linux") {
        "tar.xz"
    } else {
        "tar.gz"
    };
    let base = format!("node-v{NODE_VERSION}-{platform}-{architecture}");
    Ok(NodeDistribution {
        archive_name: format!("{base}.{extension}"),
        extracted_directory: base,
    })
}



/// 单个下载源内部最多续传几次。每次都从「已经落盘的字节」接着下，
/// 不会因为中途断一次就把 38 MB 全丢掉重来。
const DOWNLOAD_SEGMENT_ATTEMPTS: usize = 3;

/// 两次收到数据之间允许的最长间隔。超过就认为这条连接已经废了，
/// 关掉重连并续传；这比「整个请求 300 秒」的总超时宽松得多，
/// 慢但还在走的链路不会被误杀。
const DOWNLOAD_IDLE_TIMEOUT: Duration = Duration::from_secs(45);

/// 一次分段下载失败的原因，区分「值得续传再试」和「换源」。
struct SegmentFailure {
    message: String,
    retryable: bool,
}

impl SegmentFailure {
    fn retryable(message: impl Into<String>) -> Self {
        Self {
            message: message.into(),
            retryable: true,
        }
    }

    fn fatal(message: impl Into<String>) -> Self {
        Self {
            message: message.into(),
            retryable: false,
        }
    }
}

/// 下载 Node.js 安装包：按 `NODE_DIST_MIRRORS` 顺序试源，源内支持断点续传。
pub(crate) async fn download_runtime_archive(
    app: &AppHandle,
    state: &HarnessState,
    archive_name: &str,
    destination: &Path,
) -> Result<(), String> {
    let client = download_http_client("Wall Harness Desk")
        .map_err(|error| format!("创建运行时下载客户端失败：{error}"))?;
    let mut last_error = String::new();
    for (index, base) in NODE_DIST_MIRRORS.iter().enumerate() {
        let url = format!("{base}/v{NODE_VERSION}/{archive_name}");
        let label = download_source_label(base);
        if index > 0 {
            emit_runtime_progress(
                app,
                state,
                format!("换用备用下载源 {label}…"),
                Some(0.05),
                false,
                None,
            );
        }
        let mut last_fraction = 0.05_f64;
        let result = download_from_source(&client, &url, destination, &mut |downloaded, total| {
            let fraction = match total {
                Some(total) if total > 0 => 0.05 + (downloaded as f64 / total as f64).min(1.0) * 0.55,
                _ => 0.05,
            };
            if fraction - last_fraction < 0.01 {
                return;
            }
            last_fraction = fraction;
            let percent = (fraction * 100.0).round() as u8;
            let message = match total {
                Some(total) if total > 0 => format!(
                    "正在从 {label} 下载 Node.js… {percent}%（{} / {}）",
                    format_megabytes(downloaded),
                    format_megabytes(total)
                ),
                _ => format!(
                    "正在从 {label} 下载 Node.js… 已下载 {}",
                    format_megabytes(downloaded)
                ),
            };
            emit_runtime_progress(app, state, message, Some(fraction), false, None);
        })
        .await;
        match result {
            Ok(()) => return Ok(()),
            Err(error) => {
                let _ = fs::remove_file(destination);
                last_error = error;
            }
        }
    }

    Err(format!(
        "下载 Node.js 失败（已试过 {} 个下载源）：{last_error}。若是网络问题，可在「高级 → 客户端代理」里检查代理设置。",
        NODE_DIST_MIRRORS.len()
    ))
}

/// 在一个下载源上做「续传 + 重试」。
async fn download_from_source(
    client: &reqwest::Client,
    url: &str,
    destination: &Path,
    on_progress: &mut (dyn FnMut(u64, Option<u64>) + Send),
) -> Result<(), String> {
    let mut last_error = String::new();
    for attempt in 0..DOWNLOAD_SEGMENT_ATTEMPTS {
        if attempt > 0 {
            tokio::time::sleep(Duration::from_millis(800)).await;
        }
        match download_segment(client, url, destination, on_progress).await {
            Ok(()) => return Ok(()),
            Err(failure) if failure.retryable => last_error = failure.message,
            Err(failure) => return Err(failure.message),
        }
    }
    Err(last_error)
}

/// 下载一段：从已落盘的长度开始续传，写完返回。
async fn download_segment(
    client: &reqwest::Client,
    url: &str,
    destination: &Path,
    on_progress: &mut (dyn FnMut(u64, Option<u64>) + Send),
) -> Result<(), SegmentFailure> {
    let existing = fs::metadata(destination).map(|meta| meta.len()).unwrap_or(0);
    let mut request = client.get(url).header("Accept-Encoding", "identity");
    if existing > 0 {
        request = request.header("Range", format!("bytes={existing}-"));
    }
    let mut response = request.send().await.map_err(|error| {
        SegmentFailure::retryable(format!(
            "连接下载源失败：{}",
            describe_download_error(&error)
        ))
    })?;

    let status = response.status();
    if status == reqwest::StatusCode::RANGE_NOT_SATISFIABLE && existing > 0 {
        // 本地文件已经不小于远端：交给上层的完整性检查判断。
        return Ok(());
    }
    if !status.is_success() {
        let retryable = status.is_server_error() || status == reqwest::StatusCode::TOO_MANY_REQUESTS;
        return Err(SegmentFailure {
            message: format!("下载源返回 HTTP {status}"),
            retryable,
        });
    }

    // 服务端可能忽略 Range 直接给 200：那就从头写，别把整包接在旧文件后面。
    let restart = status == reqwest::StatusCode::OK;
    let start = if restart { 0 } else { existing };
    let mut file = if start == 0 {
        fs::File::create(destination)
            .map_err(|error| SegmentFailure::fatal(format!("创建 Node.js 安装包文件失败：{error}")))?
    } else {
        fs::OpenOptions::new()
            .append(true)
            .open(destination)
            .map_err(|error| {
                SegmentFailure::fatal(format!("打开 Node.js 安装包文件失败：{error}"))
            })?
    };

    let remaining = response.content_length();
    let total = remaining.map(|length| start + length);
    let mut downloaded = start;
    loop {
        let chunk = tokio::time::timeout(DOWNLOAD_IDLE_TIMEOUT, response.chunk()).await;
        match chunk {
            Err(_) => {
                return Err(SegmentFailure::retryable(format!(
                    "下载 {} 秒没有收到数据（已下载 {}），准备续传。",
                    DOWNLOAD_IDLE_TIMEOUT.as_secs(),
                    format_megabytes(downloaded)
                )))
            }
            Ok(Err(error)) => {
                return Err(SegmentFailure::retryable(format!(
                    "下载中断：{}（已下载 {}），准备续传。",
                    describe_download_error(&error),
                    format_megabytes(downloaded)
                )))
            }
            Ok(Ok(None)) => break,
            Ok(Ok(Some(bytes))) => {
                if bytes.is_empty() {
                    continue;
                }
                file.write_all(&bytes).map_err(|error| {
                    SegmentFailure::fatal(format!("保存 Node.js 安装包失败：{error}"))
                })?;
                downloaded = downloaded.saturating_add(bytes.len() as u64);
                on_progress(downloaded, total);
            }
        }
    }
    file.flush()
        .map_err(|error| SegmentFailure::fatal(format!("保存 Node.js 安装包失败：{error}")))?;

    if let Some(total) = total {
        if downloaded < total {
            return Err(SegmentFailure::retryable(format!(
                "下载不完整：{} / {}，准备续传。",
                format_megabytes(downloaded),
                format_megabytes(total)
            )));
        }
    }
    Ok(())
}

/// 下载源的主机名，用于进度与报错文案。
fn download_source_label(base: &str) -> &str {
    base.trim_start_matches("https://")
        .split('/')
        .next()
        .unwrap_or(base)
}

fn format_megabytes(bytes: u64) -> String {
    format!("{:.1} MB", bytes as f64 / (1024.0 * 1024.0))
}

/// reqwest 的 Display 只给最外层（典型是 `error decoding response body`），
/// 真正原因（超时、连接被重置）藏在 source 链里，必须一并打出来，
/// 否则日志里只有一句看起来像「解码失败」的误导。
fn describe_download_error(error: &reqwest::Error) -> String {
    let mut parts = vec![error.to_string()];
    let mut current = std::error::Error::source(error);
    while let Some(source) = current {
        let text = source.to_string();
        if parts.last().map_or(true, |last| *last != text) {
            parts.push(text);
        }
        current = source.source();
    }
    parts.join(" ← ")
}



pub(crate) fn extract_node_archive(
    archive: &Path,
    extraction_directory: &Path,
    archive_name: &str,
) -> Result<(), String> {
    fs::create_dir_all(extraction_directory)
        .map_err(|error| format!("创建 Node.js 解压目录失败：{error}"))?;

    let output = if cfg!(target_os = "windows") {
        let script = format!(
            "$ErrorActionPreference='Stop'; Expand-Archive -LiteralPath '{}' -DestinationPath '{}' -Force",
            shell_literal(archive),
            shell_literal(extraction_directory),
        );
        let mut expand = hidden_command("powershell.exe");
        expand.args(["-NoProfile", "-NonInteractive", "-Command", &script]);
        apply_no_window(&mut expand);
        expand
            .output()
            .map_err(|error| format!("解压 Node.js 失败：{error}"))?
    } else {
        let flag = if archive_name.ends_with(".tar.xz") {
            "-xJf"
        } else {
            "-xzf"
        };
        hidden_command("tar")
            .args([
                flag,
                &archive.to_string_lossy(),
                "-C",
                &extraction_directory.to_string_lossy(),
            ])
            .output()
            .map_err(|error| format!("解压 Node.js 失败：{error}"))?
    };

    if output.status.success() {
        return Ok(());
    }
    let details = String::from_utf8_lossy(&output.stderr)
        .trim()
        .chars()
        .take(1200)
        .collect::<String>();
    Err(if details.is_empty() {
        "解压 Node.js 失败。".to_string()
    } else {
        format!("解压 Node.js 失败：{details}")
    })
}


pub(crate) fn node_executable(node_root: &Path) -> PathBuf {
    if cfg!(target_os = "windows") {
        node_root.join("node.exe")
    } else {
        node_root.join("bin/node")
    }
}


pub(crate) fn dsh_executable(dsh_root: &Path) -> PathBuf {
    if cfg!(target_os = "windows") {
        dsh_root.join("node_modules/.bin/dsh.cmd")
    } else {
        dsh_root.join("node_modules/.bin/dsh")
    }
}


/// 从 dsh 可执行文件路径直接读取已安装包版本（不启动 `dsh --version`）。
///
/// exe 通常位于 `<root>/node_modules/.bin/dsh.cmd`，逐级向上查找
/// `node_modules/@deepseek-ai/dsh/package.json`；pnpm 的 junction/符号链接由文件系统透明跟随。
pub(crate) fn installed_dsh_version(exe: &Path) -> Option<String> {
    let mut dir = exe.parent();
    for _ in 0..8 {
        let current = dir?;
        let package_json = current
            .join("node_modules")
            .join("@deepseek-ai")
            .join("dsh")
            .join("package.json");
        if package_json.is_file() {
            if let Ok(text) = fs::read_to_string(&package_json) {
                if let Ok(value) = serde_json::from_str::<serde_json::Value>(&text) {
                    if let Some(version) = value.get("version").and_then(|v| v.as_str()) {
                        let version = version.trim();
                        if !version.is_empty() {
                            return Some(version.to_string());
                        }
                    }
                }
            }
        }
        dir = current.parent();
    }
    None
}


/// 把用户给出的「dsh 可执行文件」或「安装目录」展开为真实的入口文件列表。
///
/// 兼容两种目录布局：
/// 1. 根布局：`<dir>/node_modules/.bin/dsh.cmd`（`npm install --prefix <dir>` 的默认结果）；
/// 2. 版本子目录布局：`<dir>/<version>/node_modules/.bin/dsh.cmd`（旧版按版本建子目录）。
/// 输入本身是文件时原样返回（后续仍由 `is_executable` 校验）。
pub(crate) fn expand_dsh_executables(path: &Path) -> Vec<PathBuf> {
    if path.is_file() {
        return vec![path.to_path_buf()];
    }
    if !path.is_dir() {
        return Vec::new();
    }

    let mut found = Vec::new();

    // 根布局。
    let root_exe = dsh_executable(path);
    if root_exe.is_file() {
        found.push(root_exe);
    }

    // 一层版本子目录（只扫一层，避免深入 node_modules）；名称降序，较新版本排前。
    if let Ok(entries) = fs::read_dir(path) {
        let mut child_dirs: Vec<PathBuf> = entries
            .flatten()
            .map(|entry| entry.path())
            .filter(|p| p.is_dir())
            .collect();
        child_dirs.sort_by(|a, b| b.file_name().cmp(&a.file_name()));
        for child in child_dirs {
            let exe = dsh_executable(&child);
            if exe.is_file() {
                found.push(exe);
            }
        }
    }

    // 规范化去重。
    let mut unique = Vec::new();
    for exe in found {
        let normalized = normalize_path(&exe);
        if !unique
            .iter()
            .any(|existing: &PathBuf| normalize_path(existing) == normalized)
        {
            unique.push(exe);
        }
    }
    unique
}


pub(crate) fn runtime_node_path(node_root: &Path) -> String {
    let node_bin = if cfg!(target_os = "windows") {
        node_root.to_path_buf()
    } else {
        node_root.join("bin")
    };
    let mut paths = vec![node_bin];
    if let Some(existing) = env::var_os("PATH") {
        paths.extend(env::split_paths(&existing));
    }
    env::join_paths(paths)
        .map(|value| value.to_string_lossy().into_owned())
        .unwrap_or_default()
}


pub(crate) fn install_dsh_package(
    app: &AppHandle,
    state: &HarnessState,
    node_root: &Path,
    dsh_staging: &Path,
    version: &str,
    registry: Option<&str>,
) -> Result<(), String> {
    // 直接用内置 Node 跑 npm 的 JS 入口，不经过 npm.cmd / cmd.exe。
    //
    // 踩过的坑：此前在 Windows 上用 `cmd /D /S /C "…npm.cmd"` 调 npm，而 std 会把
    // 内层引号转义成 `\"`，cmd 不认反斜杠转义，于是把它当成一个名字里带引号的
    // 命令去执行 —— 日志里就是 `\"C:\…\npm.cmd\" 不是内部或外部命令`，安装 5% 就挂。
    // 走 node + npm-cli.js 没有 shell 层，参数按 argv 直传，路径带空格也不会出问题。
    let node = node_executable(node_root);
    let npm_cli = if cfg!(target_os = "windows") {
        node_root.join("node_modules/npm/bin/npm-cli.js")
    } else {
        node_root.join("lib/node_modules/npm/bin/npm-cli.js")
    };
    if !is_executable(&node) {
        return Err("Node.js 安装完成，但没有找到 node 可执行文件。".to_string());
    }
    if !npm_cli.is_file() {
        return Err("Node.js 安装完成，但没有找到 npm（npm-cli.js 缺失）。".to_string());
    }

    // Keep the bundled runtime independent from the user's global npm cache.
    // A stale or root-owned ~/.npm cache can make an otherwise valid install
    // fail with EACCES/EEXIST while npm is renaming cache entries.
    let npm_cache = preferred_runtime_root(app).join("npm-cache");
    fs::create_dir_all(&npm_cache).map_err(|error| format!("创建 npm 缓存目录失败：{error}"))?;

    let args = vec![
        npm_cli.to_string_lossy().into_owned(),
        "install".to_string(),
        "--prefix".to_string(),
        dsh_staging.to_string_lossy().into_owned(),
        "--no-audit".to_string(),
        "--no-fund".to_string(),
        "--no-update-notifier".to_string(),
        "--no-package-lock".to_string(),
        // npm 11.6+ 默认不再执行依赖的 install 脚本，dsh 的原生依赖（node-pty、
        // koffi）靠 postinstall/prebuild 备好二进制，不放行的话装完能 --version、
        // 实际起终端/子进程时才炸。这里装的是我们自己钉住版本的 dsh，恢复
        // npm 的旧行为（脚本照跑）才是正确语义。
        "--dangerously-allow-all-scripts".to_string(),
        format!("{DSH_PACKAGE}@{version}"),
    ];
    let mut command = hidden_command(&node);
    command.args(&args);
    command
        .current_dir(dsh_staging)
        .env("PATH", runtime_node_path(node_root))
        .env("npm_config_cache", &npm_cache)
        .env("NPM_CONFIG_CACHE", &npm_cache);
    // 自定义目录安装可指定镜像源；内置更新不传，沿用 npm 默认/系统配置。
    if let Some(registry) = registry {
        command.env("npm_config_registry", registry);
        command.env("NPM_CONFIG_REGISTRY", registry);
    }
    // 流式读取 npm 输出。npm install 可能持续数分钟：若用 output() 阻塞到结束，
    // 期间界面没有任何进度（用户以为进程假死、去点关闭），结束时又会一次性 emit
    // 几千行，打爆前端 IPC 与重渲染。这里用两个线程分别排空 stdout/stderr（否则
    // 管道写满会反过来阻塞 npm），原始字节累积下来供结束后写日志/拼错误详情，
    // 进度事件则按时间节流，只推最新一行。
    command
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped());
    let mut child = command
        .spawn()
        .map_err(|error| format!("启动 npm 安装失败：{error}"))?;

    let pump_output = |reader: Box<dyn std::io::Read + Send>, app: AppHandle| {
        std::thread::spawn(move || {
            use std::io::BufRead;
            let mut reader = std::io::BufReader::new(reader);
            let mut buffer = Vec::new();
            let mut line = String::new();
            let mut last_emit = std::time::Instant::now();
            loop {
                line.clear();
                match reader.read_line(&mut line) {
                    Ok(0) => break,
                    Ok(_) => {
                        buffer.extend_from_slice(line.as_bytes());
                        let trimmed = line.trim();
                        if !trimmed.is_empty()
                            && last_emit.elapsed() >= std::time::Duration::from_millis(120)
                        {
                            last_emit = std::time::Instant::now();
                            let progress_state = app.state::<HarnessState>();
                            emit_runtime_progress(
                                &app,
                                &progress_state,
                                format!("npm: {trimmed}"),
                                None,
                                false,
                                None,
                            );
                        }
                    }
                    Err(_) => break,
                }
            }
            buffer
        })
    };

    let stdout_reader = child
        .stdout
        .take()
        .ok_or_else(|| "无法读取 npm 标准输出。".to_string())?;
    let stderr_reader = child
        .stderr
        .take()
        .ok_or_else(|| "无法读取 npm 错误输出。".to_string())?;
    // 必须先启动排空线程再 wait，否则 npm 输出量大时管道写满会卡死子进程。
    let stdout_handle = pump_output(Box::new(stdout_reader), app.clone());
    let stderr_handle = pump_output(Box::new(stderr_reader), app.clone());

    // 轮询等待：支持用户取消（终止 npm 进程树），避免 child.wait() 无限阻塞、
    // 取消按钮无响应。stdout/stderr 由独立线程排空，不会因管道写满而死锁。
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) => {
                if state.runtime_install_cancel.load(Ordering::Acquire) {
                    let pid = child.id();
                    // 取消：先回收 npm 进程树（含其派生的 node），再终止直接子进程。
                    crate::winproc::kill_process_tree(pid);
                    let _ = child.kill();
                    let _ = child.wait();
                    let _ = stdout_handle.join();
                    let _ = stderr_handle.join();
                    return Err("安装已取消。".to_string());
                }
                std::thread::sleep(std::time::Duration::from_millis(200));
            }
            Err(error) => {
                return Err(format!("等待 npm 安装结束失败：{error}"));
            }
        }
    };
    let stdout_bytes = stdout_handle.join().unwrap_or_default();
    let stderr_bytes = stderr_handle.join().unwrap_or_default();

    for (stream, bytes) in [("stdout", &stdout_bytes), ("stderr", &stderr_bytes)] {
        if !bytes.is_empty() {
            emit_log(
                app,
                &state.logs,
                &format!("runtime-{stream}"),
                String::from_utf8_lossy(bytes).trim().to_string(),
            );
        }
    }

    if status.success() {
        return Ok(());
    }
    let details = String::from_utf8_lossy(&stderr_bytes)
        .trim()
        .chars()
        .rev()
        .take(1800)
        .collect::<String>()
        .chars()
        .rev()
        .collect::<String>();
    Err(if details.is_empty() {
        format!(
            "npm 安装 Wall Harness 失败（退出码 {:?}）。",
            status.code()
        )
    } else {
        format!("npm 安装 Wall Harness 失败：{details}")
    })
}


pub(crate) async fn install_runtime_inner(app: &AppHandle, state: &HarnessState) -> Result<(), String> {
    // 只有「内置 dsh 已装好」才值得跳过。这里原先用 dsh_command().is_some()，
    // 只要有系统 PATH / DSH_BIN 的 dsh 就会直接返回 Ok —— 于是在只装了系统 dsh
    // 的机器上，「安装内置 dsh」永远是个空操作：界面提示成功，实际什么都没装。
    if managed_dsh_version(Some(app)).is_some() {
        return Ok(());
    }
    if state.runtime_installing.swap(true, Ordering::AcqRel) {
        return Err("运行时正在安装，请等待当前安装完成。".to_string());
    }
    state.runtime_install_cancel.store(false, Ordering::Release);

    let runtime_root = preferred_runtime_root(app);
    let nonce = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_nanos())
        .unwrap_or_default();
    let staging = runtime_root.join(format!(".staging-{}-{nonce}", std::process::id()));
    emit_runtime_progress(
        app,
        state,
        "开始安装内置 Node.js 和 Wall Harness…",
        Some(0.0),
        false,
        None,
    );

    let result = async {
        // 优先使用安装包内置的离线运行时（构建时 --with-runtime 打入）。
        // 没有资源包、复制失败或清单非法时返回 None，继续走下面的联网下载流程。
        if let Some(bundled_version) =
            install_from_bundled_resources(app, state, &runtime_root).await?
        {
            if !is_compatible_dsh_version(&bundled_version) {
                // 与“非兼容版本只提示、不阻止”的策略一致：作者显式打包的版本
                // 仍允许安装，但要在进度里明确告知风险。
                emit_runtime_progress(
                    app,
                    state,
                    format!(
                        "内置 dsh {bundled_version} 不在兼容区间（{}），仍按打包版本安装。",
                        dsh_compat_description()
                    ),
                    Some(0.99),
                    false,
                    None,
                );
            }
            if !is_executable(&dsh_executable(
                &runtime_root.join("dsh").join(&bundled_version),
            )) {
                return Err("离线运行时复制后未找到 dsh 命令。".to_string());
            }
            return Ok(());
        }

        let distribution = node_distribution()?;
        let archive = staging.join(&distribution.archive_name);
        let extraction = staging.join("node-extracted");
        let node_root = runtime_root.join("node").join(NODE_VERSION);
        // 内置 dsh 的目标版本按 npm 上的「兼容」版本解析：不兼容的最新版（例如
        // 0.3.x）不会被选中，查不到才退回随包常量 DSH_VERSION。
        let target = resolve_bundled_dsh_target().await;
        let dsh_version = target.version.clone();
        if !is_compatible_dsh_version(&dsh_version) {
            // 兜底常量本身如果被改坏，这里必须拦住，而不是装完再报「找不到 dsh」。
            return Err(format!(
                "解析出的内置 dsh 版本 {dsh_version} 不在兼容区间内（{}）。",
                dsh_compat_description()
            ));
        }
        let dsh_root = runtime_root.join("dsh").join(&dsh_version);

        fs::create_dir_all(&staging).map_err(|error| format!("创建运行时目录失败：{error}"))?;
        fs::create_dir_all(runtime_root.join("node"))
            .map_err(|error| format!("创建 Node.js 目录失败：{error}"))?;
        fs::create_dir_all(runtime_root.join("dsh"))
            .map_err(|error| format!("创建 Harness 目录失败：{error}"))?;

        if !is_executable(&node_executable(&node_root)) {
            emit_runtime_progress(
                app,
                state,
                format!("正在下载 Node.js {NODE_VERSION}…"),
                Some(0.05),
                false,
                None,
            );
            download_runtime_archive(app, state, &distribution.archive_name, &archive).await?;
            emit_runtime_progress(app, state, "正在解压 Node.js…", Some(0.68), false, None);
            extract_node_archive(&archive, &extraction, &distribution.archive_name)?;
            let extracted_root = extraction.join(&distribution.extracted_directory);
            if !extracted_root.is_dir() {
                return Err("Node.js 安装包内容不完整。".to_string());
            }
            if node_root.exists() {
                fs::remove_dir_all(&node_root)
                    .map_err(|error| format!("替换 Node.js 运行时失败：{error}"))?;
            }
            fs::rename(&extracted_root, &node_root)
                .map_err(|error| format!("保存 Node.js 运行时失败：{error}"))?;
        }

        if !is_executable(&node_executable(&node_root)) {
            return Err("Node.js 安装后未找到可执行文件。".to_string());
        }

        if !is_executable(&dsh_executable(&dsh_root)) {
            let dsh_staging = staging.join("dsh");
            fs::create_dir_all(&dsh_staging)
                .map_err(|error| format!("创建 Harness 安装目录失败：{error}"))?;
            // 版本选择要讲清楚：用户看到的必须是「装哪个、为什么不装更新的」。
            if let Some(skipped) = &target.skipped_incompatible {
                emit_runtime_progress(
                    app,
                    state,
                    format!(
                        "npm 上已有 {skipped}，但超出{}，将安装 {dsh_version}。",
                        dsh_compat_description()
                    ),
                    Some(0.74),
                    false,
                    None,
                );
            } else if !target.from_npm {
                emit_runtime_progress(
                    app,
                    state,
                    format!(
                        "未能从 npm 获取版本清单，使用随包兜底版本 {dsh_version}（{}）。",
                        dsh_compat_description()
                    ),
                    Some(0.74),
                    false,
                    None,
                );
            }
            emit_runtime_progress(
                app,
                state,
                format!("正在安装 Wall Harness {dsh_version}…"),
                Some(0.78),
                false,
                None,
            );
            install_dsh_package(app, state, &node_root, &dsh_staging, &dsh_version, None)?;
            emit_runtime_progress(
                app,
                state,
                "正在整理 Harness 运行时…",
                Some(0.93),
                false,
                None,
            );
            if !is_executable(&dsh_executable(&dsh_staging)) {
                return Err("npm 安装完成，但没有生成 dsh 命令。".to_string());
            }
            if dsh_root.exists() {
                fs::remove_dir_all(&dsh_root)
                    .map_err(|error| format!("替换 Harness 运行时失败：{error}"))?;
            }
            fs::rename(&dsh_staging, &dsh_root)
                .map_err(|error| format!("保存 Harness 运行时失败：{error}"))?;
        }

        if !is_executable(&dsh_executable(&dsh_root)) {
            return Err("Wall Harness 安装后未找到 dsh 命令。".to_string());
        }
        Ok(())
    }
    .await;

    let _ = fs::remove_dir_all(&staging);
    state.runtime_installing.store(false, Ordering::Release);
    match result {
        Ok(()) => {
            // 内置 dsh 只留在应用自己的 runtime 目录，不写用户 PATH；
            // 安装完顺手清掉历史遗留的包装脚本。
            unlink_dsh_from_path(app);
            emit_runtime_progress(app, state, "运行时安装完成。", Some(1.0), true, None);
            Ok(())
        }
        Err(error) => {
            emit_runtime_progress(
                app,
                state,
                "运行时安装失败。",
                None,
                true,
                Some(error.clone()),
            );
            Err(error)
        }
    }
}


// ============ 安装包内置离线运行时（可选，默认不打包）============
//
// 由 scripts/bundle-runtime.mjs 在显式开启 --with-runtime 时生成，经
// tauri.bundled.conf.json 的 resources 映射到安装目录的 bundled-runtime/。
// 首启安装时优先把它复制到可写的 app-data runtime 目录（与联网安装同一套
// managed 目录结构），复制失败或资源缺失则回退到原有联网下载流程。

#[derive(serde::Deserialize)]
struct BundledRuntimeManifest {
    dsh_version: String,
    node_version: String,
    #[serde(default)]
    platform: String,
    #[serde(default)]
    arch: String,
    /// 归档文件名（位于 bundled-runtime/ 下）。旧版散文件布局没有该字段，
    /// 反序列化得到空串，此时按缺失归档处理并回退联网安装。
    #[serde(default)]
    archive: String,
    #[serde(default)]
    archive_size: u64,
    #[serde(default)]
    archive_sha256: String,
}

/// 版本号只允许安全文件名字符，防止 manifest 被篡改后写出 runtime 目录。
fn is_safe_runtime_version(value: &str) -> bool {
    let v = value.trim();
    !v.is_empty()
        && v.len() <= 64
        && v != "."
        && v != ".."
        && v.chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_' | '+'))
}

/// 归档文件名只允许单层安全文件名（禁止路径分隔符与 `..`），防止 manifest 被
/// 篡改后读到资源目录之外的文件。
fn is_safe_archive_name(name: &str) -> bool {
    let n = name.trim();
    !n.is_empty()
        && n.len() <= 128
        && n != "."
        && n != ".."
        && !n.contains('/')
        && !n.contains('\\')
        && n.chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_'))
}

/// 流式计算文件 sha256，用于校验内置归档完整性（sha2 已在依赖中）。
fn sha256_file_hex(path: &Path) -> Result<String, String> {
    use sha2::{Digest, Sha256};
    let mut file = fs::File::open(path)
        .map_err(|error| format!("打开归档 {} 失败：{error}", path.display()))?;
    let mut hasher = Sha256::new();
    let mut buffer = [0u8; 64 * 1024];
    loop {
        let read = std::io::Read::read(&mut file, &mut buffer)
            .map_err(|error| format!("读取归档 {} 失败：{error}", path.display()))?;
        if read == 0 {
            break;
        }
        hasher.update(&buffer[..read]);
    }
    Ok(format!("{:x}", hasher.finalize()))
}

/// 把内置 runtime.zip 解压到目标目录。Windows 优先用系统自带 tar（bsdtar，
/// 支持 zip 与长路径），失败再回退 PowerShell Expand-Archive；Unix 用 unzip，
/// 缺失时尝试 tar（macOS bsdtar 支持 zip）。解压是阻塞 IO，调用方应放到
/// spawn_blocking，避免卡住 async 运行时。
fn extract_runtime_archive_blocking(archive: &Path, destination: &Path) -> Result<(), String> {
    fs::create_dir_all(destination)
        .map_err(|error| format!("创建解压目录 {} 失败：{error}", destination.display()))?;

    let output = if cfg!(windows) {
        let tar_attempt = hidden_command("tar.exe")
            .args([
                "-xf",
                &archive.to_string_lossy(),
                "-C",
                &destination.to_string_lossy(),
            ])
            .output();
        match tar_attempt {
            Ok(output) if output.status.success() => output,
            _ => {
                // tar 不存在或解压失败时回退 Expand-Archive（PowerShell 7/.NET 支持长路径）。
                let script = format!(
                    "$ErrorActionPreference='Stop'; Expand-Archive -LiteralPath '{}' -DestinationPath '{}' -Force",
                    shell_literal(archive),
                    shell_literal(destination),
                );
                let mut expand = hidden_command("powershell.exe");
                expand.args(["-NoProfile", "-NonInteractive", "-Command", &script]);
                apply_no_window(&mut expand);
                expand
                    .output()
                    .map_err(|error| format!("解压内置运行时失败：{error}"))?
            }
        }
    } else {
        // macOS 自带 bsdtar（可直接解 zip）；Linux 多为 GNU tar（不支持 zip），
        // 且最小化镜像可能没有 unzip。因此依次尝试 unzip / tar / python3 zipfile，
        // 任一成功即可；全部失败时给出可操作的安装提示。
        let archive_arg = archive.to_string_lossy().to_string();
        let destination_arg = destination.to_string_lossy().to_string();
        let attempts: [(&str, Vec<String>); 3] = [
            (
                "unzip",
                vec![
                    "-q".into(),
                    "-o".into(),
                    archive_arg.clone(),
                    "-d".into(),
                    destination_arg.clone(),
                ],
            ),
            (
                "tar",
                vec![
                    "-xf".into(),
                    archive_arg.clone(),
                    "-C".into(),
                    destination_arg.clone(),
                ],
            ),
            (
                "python3",
                vec![
                    "-m".into(),
                    "zipfile".into(),
                    "-e".into(),
                    archive_arg,
                    destination_arg,
                ],
            ),
        ];

        let mut extracted: Option<std::process::Output> = None;
        let mut last_detail = String::new();
        for (program, args) in attempts {
            match hidden_command(program).args(&args).output() {
                Ok(output) if output.status.success() => {
                    extracted = Some(output);
                    break;
                }
                Ok(output) => {
                    last_detail = String::from_utf8_lossy(&output.stderr)
                        .trim()
                        .chars()
                        .take(800)
                        .collect();
                }
                Err(error) => {
                    last_detail = error.to_string();
                }
            }
        }

        match extracted {
            Some(output) => output,
            None => {
                return Err(format!(
                    "解压内置运行时失败：未找到可用的 zip 解压工具（unzip / tar / python3），或解压出错。\
                     Linux 可执行 `sudo apt-get install -y unzip`（或使用 python3）后重试。{last_detail}"
                ));
            }
        }
    };

    if output.status.success() {
        // Windows 打包的 zip 不携带 Unix 可执行位，macOS/Linux 解压后必须补权限，
        // 否则 node 与 dsh 启动脚本会因 Permission denied 无法运行。
        #[cfg(unix)]
        fix_unix_runtime_permissions(destination);
        Ok(())
    } else {
        let details = String::from_utf8_lossy(&output.stderr)
            .trim()
            .chars()
            .take(1200)
            .collect::<String>();
        Err(if details.is_empty() {
            "解压内置运行时失败。".to_string()
        } else {
            format!("解压内置运行时失败：{details}")
        })
    }
}

/// 解压后为 Unix 补可执行位。Windows 上生成的 zip 通常把所有文件标记为
/// 0644/目录 0755，导致 macOS/Linux 下 `node` 二进制与 `node_modules/.bin/*`
/// 启动脚本（多为符号链接）没有 x 位。这里只补已知入口，避免给海量 JS 误加权限。
#[cfg(unix)]
fn fix_unix_runtime_permissions(root: &Path) {
    use std::os::unix::fs::PermissionsExt;

    fn chmod_executable(path: &Path) {
        // 先确认是普通文件或符号链接；set_permissions 对符号链接作用于目标
        // （chmod(2) 语义），正好把 .bin/dsh 指向的 bin.js 一并加上执行位。
        if let Ok(meta) = fs::symlink_metadata(path) {
            if meta.is_file() || meta.file_type().is_symlink() {
                let _ = fs::set_permissions(path, fs::Permissions::from_mode(0o755));
            }
        }
    }

    // node/<version>/bin/node
    if let Ok(entries) = fs::read_dir(root.join("node")) {
        for entry in entries.flatten() {
            let node_bin = entry.path().join("bin").join("node");
            if node_bin.exists() {
                chmod_executable(&node_bin);
            }
        }
    }

    // dsh/<version>/node_modules/.bin/*（dsh/npm/npx 等 shim 或符号链接）
    if let Ok(entries) = fs::read_dir(root.join("dsh")) {
        for version in entries.flatten() {
            let bin_dir = version.path().join("node_modules").join(".bin");
            if let Ok(bin_entries) = fs::read_dir(&bin_dir) {
                for bin in bin_entries.flatten() {
                    chmod_executable(&bin.path());
                }
            }
        }
    }
}

/// 定位安装包内的 bundled-runtime 目录（必须含 manifest.json）。
fn bundled_resource_root(app: &AppHandle) -> Option<PathBuf> {
    let mut candidates: Vec<PathBuf> = Vec::new();
    if let Ok(resource_dir) = app.path().resource_dir() {
        candidates.push(resource_dir.join("bundled-runtime"));
        candidates.push(resource_dir.join("resources").join("bundled-runtime"));
    }
    // 开发期 / 直接运行 target 下 exe：src-tauri/resources/bundled-runtime。
    if let Ok(exe) = std::env::current_exe() {
        if let Some(dir) = exe.parent() {
            candidates.push(dir.join("resources").join("bundled-runtime"));
            candidates.push(dir.join("..").join("resources").join("bundled-runtime"));
            candidates.push(dir.join("..").join("..").join("resources").join("bundled-runtime"));
        }
    }
    candidates
        .into_iter()
        .find(|path| path.join("manifest.json").is_file())
}


/// 若安装包内置了离线运行时，把 runtime.zip 解压到可写的 app-data runtime 目录。
///
/// 返回 Ok(Some(version)) 表示已离线就位；Ok(None) 表示没有可用归档或解压
/// 失败，调用方应回退到联网安装。解压先落临时目录、成功后同盘 rename，避免
/// 半成品被 managed 版本扫描误判为“已安装”。
async fn install_from_bundled_resources(
    app: &AppHandle,
    state: &HarnessState,
    runtime_root: &Path,
) -> Result<Option<String>, String> {
    let Some(resource_root) = bundled_resource_root(app) else {
        return Ok(None);
    };

    let manifest_text = match fs::read_to_string(resource_root.join("manifest.json")) {
        Ok(text) => text,
        Err(_) => return Ok(None),
    };
    let manifest: BundledRuntimeManifest = match serde_json::from_str(&manifest_text) {
        Ok(manifest) => manifest,
        Err(_) => {
            emit_runtime_progress(
                app,
                state,
                "安装包内置运行时清单无法解析，改用在线安装。",
                None,
                false,
                None,
            );
            return Ok(None);
        }
    };

    let dsh_version = manifest.dsh_version.trim().to_string();
    let node_version = manifest.node_version.trim().to_string();
    if !is_safe_runtime_version(&dsh_version) || !is_safe_runtime_version(&node_version) {
        return Ok(None);
    }

    // 防止把其他操作系统/架构的预置运行时复制到本机（原生依赖二进制不通用）。
    let current_platform = if cfg!(windows) {
        "win"
    } else if cfg!(target_os = "macos") {
        "darwin"
    } else {
        "linux"
    };
    let current_arch = if cfg!(target_arch = "x86_64") {
        "x64"
    } else if cfg!(target_arch = "aarch64") {
        "arm64"
    } else {
        "other"
    };
    if !manifest.platform.is_empty() && manifest.platform != current_platform {
        emit_runtime_progress(
            app,
            state,
            format!("安装包内置运行时面向 {}，与当前系统不匹配，改用在线安装。", manifest.platform),
            None,
            false,
            None,
        );
        return Ok(None);
    }
    if !manifest.arch.is_empty()
        && current_arch != "other"
        && manifest.arch != current_arch
    {
        emit_runtime_progress(
            app,
            state,
            format!("安装包内置运行时面向 {} 架构，与当前机器不匹配，改用在线安装。", manifest.arch),
            None,
            false,
            None,
        );
        return Ok(None);
    }

    // 单归档布局：manifest 只描述一个 runtime.zip（zip 内为 dsh/<ver>、node/<ver>）。
    let archive_name = if manifest.archive.trim().is_empty() {
        "runtime.zip".to_string()
    } else {
        manifest.archive.trim().to_string()
    };
    if !is_safe_archive_name(&archive_name) {
        return Ok(None);
    }
    let archive_path = resource_root.join(&archive_name);
    if !archive_path.is_file() {
        emit_runtime_progress(
            app,
            state,
            "安装包缺少内置运行时归档，改用在线安装。",
            None,
            false,
            None,
        );
        return Ok(None);
    }

    // 先做廉价的字节数校验：manifest 记录了大小且与实际不符时直接回退，
    // 避免对截断/损坏的数百 MB 归档再做一次完整 sha256。
    if manifest.archive_size > 0 {
        match std::fs::metadata(&archive_path) {
            Ok(meta) if meta.len() == manifest.archive_size => {}
            Ok(_) => {
                emit_runtime_progress(
                    app,
                    state,
                    "内置运行时归档大小不符，改用在线安装。",
                    None,
                    false,
                    None,
                );
                return Ok(None);
            }
            Err(error) => {
                emit_runtime_progress(
                    app,
                    state,
                    &format!("读取内置归档大小失败（{error}），改用在线安装。"),
                    None,
                    false,
                    None,
                );
                return Ok(None);
            }
        }
    }

    // manifest 带 sha256 时校验归档完整性；不匹配则回退联网，避免解压损坏文件。
    if !manifest.archive_sha256.trim().is_empty() {
        let expected = manifest.archive_sha256.trim();
        match sha256_file_hex(&archive_path) {
            Ok(actual) if actual.eq_ignore_ascii_case(expected) => {}
            Ok(_) => {
                emit_runtime_progress(
                    app,
                    state,
                    "内置运行时归档校验失败，改用在线安装。",
                    None,
                    false,
                    None,
                );
                return Ok(None);
            }
            Err(error) => {
                emit_runtime_progress(
                    app,
                    state,
                    &format!("读取内置归档失败（{error}），改用在线安装。"),
                    None,
                    false,
                    None,
                );
                return Ok(None);
            }
        }
    }

    let dsh_dst = runtime_root.join("dsh").join(&dsh_version);
    let node_dst = runtime_root.join("node").join(&node_version);

    // 已完整存在：幂等跳过（不再解压/校验归档）。
    if is_executable(&dsh_executable(&dsh_dst))
        && is_executable(&node_executable(&node_dst))
    {
        return Ok(Some(dsh_version));
    }

    fs::create_dir_all(runtime_root.join("dsh"))
        .map_err(|error| format!("创建 dsh 目录失败：{error}"))?;
    fs::create_dir_all(runtime_root.join("node"))
        .map_err(|error| format!("创建 Node 目录失败：{error}"))?;

    let nonce = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_nanos())
        .unwrap_or_default();
    let staging = runtime_root.join(format!(".bundled-staging-{}-{nonce}", std::process::id()));
    let _ = fs::remove_dir_all(&staging);
    fs::create_dir_all(&staging).map_err(|error| format!("创建临时目录失败：{error}"))?;

    let node_stage = staging.join("node").join(&node_version);
    let dsh_stage = staging.join("dsh").join(&dsh_version);

    // 解压是阻塞 IO，放到 blocking 线程池，避免卡住 async worker / 界面。
    emit_runtime_progress(
        app,
        state,
        format!("正在解压内置运行时（Node {node_version} / Harness {dsh_version}，数百 MB）…"),
        Some(0.08),
        false,
        None,
    );
    let archive_for_thread = archive_path.clone();
    let staging_for_thread = staging.clone();
    let extract_join = tauri::async_runtime::spawn_blocking(move || {
        extract_runtime_archive_blocking(&archive_for_thread, &staging_for_thread)
    })
    .await;

    let extract_result = match extract_join {
        Ok(result) => result,
        Err(join_error) => {
            let _ = fs::remove_dir_all(&staging);
            emit_runtime_progress(
                app,
                state,
                &format!("解压内置运行时任务被取消：{join_error}"),
                None,
                false,
                None,
            );
            return Ok(None);
        }
    };
    if let Err(error) = extract_result {
        let _ = fs::remove_dir_all(&staging);
        emit_runtime_progress(
            app,
            state,
            format!("离线解压失败（{error}），改用在线安装。"),
            None,
            false,
            None,
        );
        return Ok(None);
    }

    // 解压后必须能找到两个可执行文件，否则视为归档损坏，回退联网。
    if !is_executable(&dsh_executable(&dsh_stage))
        || !is_executable(&node_executable(&node_stage))
    {
        let _ = fs::remove_dir_all(&staging);
        emit_runtime_progress(
            app,
            state,
            "内置运行时归档内容不完整，改用在线安装。",
            None,
            false,
            None,
        );
        return Ok(None);
    }

    // 同盘 rename 原子切换；目标已存在（理论上前面已判可执行）时先清掉。
    // 若某组件目标已完整（例如只缺 dsh），丢弃解压出的对应目录，避免无谓覆盖。
    if is_executable(&node_executable(&node_dst)) {
        let _ = fs::remove_dir_all(&node_stage);
    } else {
        if node_dst.exists() {
            let _ = fs::remove_dir_all(&node_dst);
        }
        fs::rename(&node_stage, &node_dst)
            .map_err(|error| format!("保存 Node 运行时失败：{error}"))?;
    }
    if is_executable(&dsh_executable(&dsh_dst)) {
        let _ = fs::remove_dir_all(&dsh_stage);
    } else {
        if dsh_dst.exists() {
            let _ = fs::remove_dir_all(&dsh_dst);
        }
        fs::rename(&dsh_stage, &dsh_dst)
            .map_err(|error| format!("保存 Harness 运行时失败：{error}"))?;
    }
    let _ = fs::remove_dir_all(&staging);

    if !is_executable(&dsh_executable(&dsh_dst)) {
        emit_runtime_progress(
            app,
            state,
            "离线解压后未找到 dsh 命令，改用在线安装。",
            None,
            false,
            None,
        );
        return Ok(None);
    }

    emit_runtime_progress(
        app,
        state,
        format!("已从安装包离线安装 Harness {dsh_version}。"),
        Some(0.97),
        false,
        None,
    );
    Ok(Some(dsh_version))
}


// ============ 运行时来源偏好（设置页「运行时来源」三选一）============

/// 偏好文件名：与 update.json 同级，单独存放，避免互相覆盖。
const RUNTIME_PREFERENCE_FILE: &str = "runtime-preference.json";

/// 运行时来源偏好在后端的结构。
///
/// `mode` 是用户真正选择的来源；`prefer_bundled` 只保留给旧配置（历史版本
/// 只有一个布尔开关）——读到 `prefer_bundled: true` 且没有 `mode` 时按
/// `bundled` 处理，写入时两者始终保持一致。
#[derive(Serialize, Deserialize, Clone, Debug)]
pub(crate) struct RuntimePreference {
    #[serde(default)]
    pub(crate) prefer_bundled: bool,
    #[serde(default)]
    pub(crate) mode: RuntimeMode,
    /// 用户锁定的内置 dsh 版本（`runtime/dsh/<version>/`）。
    /// 为空表示「跟随已装的最高版本」，即历史行为；非空时即使装了更新的版本也不切换，
    /// 直到用户在设置页里另选一份。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) dsh_version: Option<String>,
    /// 用户在「系统 dsh 版本」列表里选定的那一份（可执行文件的绝对路径）。
    /// 为空表示按 DSH_BIN → PATH 的顺序自动取第一个；与 `dsh_version` 互不影响，
    /// 所以「系统选 A 版、内置选 B 版」能同时记住。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) system_dsh_path: Option<String>,
    /// 当前选定系统 dsh 路径探测到的版本号。仅作配置留痕/排查，不参与运行时选择：
    /// 真正的生效版本以 `RuntimeStatus.version` 的实时探测为准；探测失败时缺省。
    /// 与 `dsh_version`（内置版本锁定）互不影响，避免把系统版本误写成内置锁定。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) system_dsh_version: Option<String>,
    /// 用户在设置页手动添加的系统 dsh 可执行文件路径（独立 npm prefix、任意目录）。
    /// 这些路径不在 DSH_BIN / PATH 自动探测范围内，但会并入系统 dsh 候选列表，
    /// 可切换、可移除；只保存在本应用偏好里，不写 Windows 系统环境变量。
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(crate) custom_system_dsh_paths: Vec<String>,
    /// 用户主动「切换」到系统/自定义 dsh 时，若它明确损坏（入口缺失 / 无法执行），
    /// 是否自动切到「自动」来源、准备可用运行时并重试一次。默认 `true`。
    /// 仅作用于切换动作；普通启动 / 重启仍走前端重试与崩溃自愈，不自动改来源。
    #[serde(default = "default_true")]
    pub(crate) auto_fallback_on_broken: bool,
    /// 用户主动「切换」到系统/自定义 dsh 时，若它静默超时（进程活着但宽限内无 Web
    /// 响应），是否自动回退一次。默认 `true`；会话内仍只回退一次以防循环。
    #[serde(default = "default_true")]
    pub(crate) auto_fallback_on_hang: bool,
    /// 普通启动 / 重启遇到「静默超时」时，是否由前端按既有策略重试（默认 3 次）。
    /// 默认 `true`；关闭后首次判定超时即直接提示失败，不再重复等待。仅控制重试，
    /// 不改变运行时来源（普通启动本就不自动回退）。
    #[serde(default = "default_true")]
    pub(crate) retry_on_startup_hang: bool,
}

/// 旧配置缺少新增布尔字段时按「开启」处理，避免升级后行为突变。
fn default_true() -> bool {
    true
}

impl Default for RuntimePreference {
    fn default() -> Self {
        Self {
            prefer_bundled: false,
            mode: RuntimeMode::default(),
            dsh_version: None,
            system_dsh_path: None,
            system_dsh_version: None,
            custom_system_dsh_paths: Vec::new(),
            auto_fallback_on_broken: true,
            auto_fallback_on_hang: true,
            retry_on_startup_hang: true,
        }
    }
}

impl RuntimePreference {
    /// 旧配置迁移：只有 prefer_bundled=true 时等价于 bundled。
    fn effective_mode(&self) -> RuntimeMode {
        if self.mode == RuntimeMode::Auto && self.prefer_bundled {
            RuntimeMode::Bundled
        } else {
            self.mode
        }
    }

    /// 在原偏好上换来源，其余字段（版本锁定）原样保留。
    fn with_mode(&self, mode: RuntimeMode) -> RuntimePreference {
        RuntimePreference {
            prefer_bundled: mode == RuntimeMode::Bundled,
            mode,
            dsh_version: self.dsh_version.clone(),
            system_dsh_path: self.system_dsh_path.clone(),
            system_dsh_version: self.system_dsh_version.clone(),
            custom_system_dsh_paths: self.custom_system_dsh_paths.clone(),
            auto_fallback_on_broken: self.auto_fallback_on_broken,
            auto_fallback_on_hang: self.auto_fallback_on_hang,
            retry_on_startup_hang: self.retry_on_startup_hang,
        }
    }
}

/// 偏好文件路径（app_data_dir）。目录不存在时先创建，保证首次写不会失败。
fn runtime_preference_path(app: &AppHandle) -> Result<PathBuf, String> {
    let dir = app
        .path()
        .app_data_dir()
        .map_err(|error| format!("定位运行时偏好目录失败：{error}"))?;
    if !dir.exists() {
        fs::create_dir_all(&dir)
            .map_err(|error| format!("创建运行时偏好目录失败：{error}"))?;
    }
    Ok(dir.join(RUNTIME_PREFERENCE_FILE))
}

/// 读取偏好；文件缺失或损坏时按默认（不强制内置）处理，绝不阻塞启动。
pub(crate) fn load_runtime_preference(app: &AppHandle) -> RuntimePreference {
    let Ok(path) = runtime_preference_path(app) else {
        return RuntimePreference::default();
    };
    match fs::read_to_string(&path) {
        Ok(text) => serde_json::from_str(text.trim()).unwrap_or_default(),
        Err(_) => RuntimePreference::default(),
    }
}

/// 用户选择的运行时来源（供 dsh_command 过滤候选）。
pub(crate) fn runtime_mode(app: &AppHandle) -> RuntimeMode {
    load_runtime_preference(app).effective_mode()
}

/// 切换到系统/自定义 dsh 失败时，是否允许按失败类型自动回退到可用运行时。
/// `hang=true` 查静默超时开关，否则查明确损坏开关。默认都开启。
pub(crate) fn auto_fallback_enabled(app: &AppHandle, hang: bool) -> bool {
    let pref = load_runtime_preference(app);
    if hang {
        pref.auto_fallback_on_hang
    } else {
        pref.auto_fallback_on_broken
    }
}

/// 普通启动 / 重启遇到静默超时时，是否允许前端按既有策略重试。默认开启；
/// 关闭后后端返回快速失败标记，前端首次超时即停止重试。
pub(crate) fn retry_on_startup_hang_enabled(app: &AppHandle) -> bool {
    load_runtime_preference(app).retry_on_startup_hang
}

/// 写入偏好并立即返回最新值。
pub(crate) fn save_runtime_preference(app: &AppHandle, pref: &RuntimePreference) -> Result<(), String> {
    let path = runtime_preference_path(app)?;
    let json = serde_json::to_string_pretty(pref)
        .map_err(|error| format!("序列化运行时偏好失败：{error}"))?;
    fs::write(&path, format!("{json}\n"))
        .map_err(|error| format!("写入运行时偏好失败：{error}"))
}

// command(async)：读偏好文件并校验内置可执行文件（可能 stat/起子进程），不能占用主线程。
#[tauri::command(async)]
pub fn get_runtime_preference(app: AppHandle) -> RuntimePreference {
    let mut pref = load_runtime_preference(&app);
    pref.mode = pref.effective_mode();
    pref.prefer_bundled = pref.mode == RuntimeMode::Bundled;
    pref
}

/// 写入运行时来源。`mode` 是新的三选一（auto / bundled / system）；
/// `preferBundled` 仅为兼容旧前端，`mode` 缺省时才生效。
// command(async)：写偏好文件，避免在主线程做磁盘 IO。
#[tauri::command(async)]
pub fn set_runtime_preference(
    app: AppHandle,
    mode: Option<String>,
    prefer_bundled: Option<bool>,
) -> Result<RuntimePreference, String> {
    let next = match mode.as_deref() {
        Some("bundled") => RuntimeMode::Bundled,
        Some("system") => RuntimeMode::System,
        Some("auto") | Some("") | None => {
            if mode.is_none() && prefer_bundled.unwrap_or(false) {
                RuntimeMode::Bundled
            } else {
                RuntimeMode::Auto
            }
        }
        Some(other) => return Err(format!("未知的运行时来源：{other}")),
    };
    let pref = load_runtime_preference(&app).with_mode(next);
    save_runtime_preference(&app, &pref)?;
    Ok(pref)
}

/// 设置「切换到系统 dsh 时，明确损坏是否自动回退一次」。
#[tauri::command(async)]
pub fn set_auto_fallback_on_broken(
    app: AppHandle,
    enabled: bool,
) -> Result<RuntimePreference, String> {
    let mut pref = load_runtime_preference(&app);
    pref.auto_fallback_on_broken = enabled;
    save_runtime_preference(&app, &pref)?;
    Ok(pref)
}

/// 设置「切换到系统 dsh 时，静默超时是否自动回退一次」。
#[tauri::command(async)]
pub fn set_auto_fallback_on_hang(
    app: AppHandle,
    enabled: bool,
) -> Result<RuntimePreference, String> {
    let mut pref = load_runtime_preference(&app);
    pref.auto_fallback_on_hang = enabled;
    save_runtime_preference(&app, &pref)?;
    Ok(pref)
}

/// 设置「普通启动 / 重启遇到静默超时是否自动重试」。关闭后首次超时即直接失败。
#[tauri::command(async)]
pub fn set_retry_on_startup_hang(
    app: AppHandle,
    enabled: bool,
) -> Result<RuntimePreference, String> {
    let mut pref = load_runtime_preference(&app);
    pref.retry_on_startup_hang = enabled;
    save_runtime_preference(&app, &pref)?;
    Ok(pref)
}


/// 用户锁定的内置 dsh 版本。只有目录真的可执行时才认，否则视为「未锁定」，
/// 让选择逻辑回落到最高版本，避免偏好文件里留着一个被删掉的版本把运行时卡死。
pub(crate) fn pinned_dsh_version(app: &AppHandle) -> Option<String> {
    let pinned = load_runtime_preference(app).dsh_version?;
    managed_dsh_version_paths(Some(app))
        .into_iter()
        .find(|(version, path)| version == &pinned && is_executable(&dsh_executable(path)))
        .map(|(version, _)| version)
}


/// 内置 dsh 的版本目录，按「锁定的版本优先、其余从新到旧」排序。
/// 供 `dsh_command` 解析 bundled 候选使用。
pub(crate) fn active_managed_dsh_version_paths(app: Option<&AppHandle>) -> Vec<(String, PathBuf)> {
    let mut paths = managed_dsh_version_paths(app);
    if let Some(pinned) = app.and_then(pinned_dsh_version) {
        if let Some(index) = paths.iter().position(|(version, _)| version == &pinned) {
            let entry = paths.remove(index);
            paths.insert(0, entry);
        }
    }
    paths
}


/// 当前「内置那份」会用的版本号：锁定版本优先，否则最高版本。
pub(crate) fn active_managed_dsh_version(app: Option<&AppHandle>) -> Option<String> {
    active_managed_dsh_version_paths(app)
        .into_iter()
        .find(|(_, path)| is_executable(&dsh_executable(path)))
        .map(|(version, _)| version)
}


/// 递归统计目录体积。符号链接不跟随（`.bin` 下的链接会造成重复统计甚至环）。
fn directory_size(root: &Path) -> u64 {
    let mut total = 0u64;
    let mut stack = vec![root.to_path_buf()];
    while let Some(directory) = stack.pop() {
        let Ok(entries) = fs::read_dir(&directory) else {
            continue;
        };
        for entry in entries.flatten() {
            let Ok(file_type) = entry.file_type() else {
                continue;
            };
            if file_type.is_symlink() {
                continue;
            }
            if file_type.is_dir() {
                stack.push(entry.path());
            } else if let Ok(metadata) = entry.metadata() {
                total = total.saturating_add(metadata.len());
            }
        }
    }
    total
}


/// 列出全部已安装的内置 dsh 版本（含体积、安装时间、是否兼容、是否当前选中）。
fn collect_dsh_versions(app: &AppHandle) -> Vec<DshVersionInfo> {
    let active = active_managed_dsh_version(Some(app));
    managed_dsh_version_paths(Some(app))
        .into_iter()
        .map(|(version, path)| {
            let installed_at = fs::metadata(&path)
                .and_then(|metadata| metadata.modified())
                .ok()
                .and_then(|time| time.duration_since(UNIX_EPOCH).ok())
                .map(|elapsed| elapsed.as_secs() as i64);
            DshVersionInfo {
                compatible: is_compatible_dsh_version(&version),
                active: active.as_deref() == Some(version.as_str()),
                size_bytes: directory_size(&path),
                installed_at,
                path: path.to_string_lossy().into_owned(),
                version,
            }
        })
        .collect()
}


// command(async)：collect_dsh_versions 会递归统计每个内置版本目录的体积（单份可达
// 数百 MB、大量小文件）并做可执行校验。若在主线程同步执行，切换完成后刷新列表会让
// 窗口长时间「未响应」、设置面板关闭按钮点不动。command(async) 把它放到 async 运行时
// 线程，前端 await 契约不变。
#[tauri::command(async)]
pub fn list_dsh_versions(app: AppHandle) -> Vec<DshVersionInfo> {
    collect_dsh_versions(&app)
}


/// 列出「系统 / 自定义」来源里本机可用的每一份 dsh。
///
/// 要探测每份的 `--version`，每份都是一次子进程，放到阻塞线程里跑，
/// 免得把主线程（也就是界面）卡住。
#[tauri::command]
pub async fn list_system_dsh_versions(app: AppHandle) -> Result<Vec<SystemDshVersionInfo>, String> {
    tauri::async_runtime::spawn_blocking(move || system_dsh_versions(&app))
        .await
        .map_err(|error| format!("探测系统 dsh 失败：{error}"))
}


/// 校验并写入「系统 dsh 用哪一份」：路径必须可执行、非内置、且在探测结果里。
pub(crate) fn apply_system_dsh_path(app: &AppHandle, pref: &mut RuntimePreference, path: &str) -> Result<(), String> {
    // 兼容传入安装目录（根布局/版本父目录）：展开为具体入口；多版本时要求用户选具体文件。
    let input = PathBuf::from(path);
    let expanded = expand_dsh_executables(&input);
    let chosen = match expanded.len() {
        0 => {
            return Err(format!(
                "{path} 不是一个可执行的 dsh，或该目录下没有 node_modules/.bin/dsh。"
            ));
        }
        1 => expanded.into_iter().next().unwrap(),
        _ => {
            return Err(
                "该目录下存在多个 dsh 版本，请在列表中选择具体的 dsh.cmd。".to_string(),
            );
        }
    };
    if !is_executable(&chosen) {
        return Err(format!("{} 不是一个可执行的 dsh。", chosen.display()));
    }
    if is_managed_candidate(app, &chosen) {
        return Err("内置 dsh 不是系统来源，请在列表里选「内置 dsh」下的那一行。".to_string());
    }

    let normalized_chosen = normalize_path(&chosen);
    let candidates = system_dsh_versions(app);
    let matched = candidates
        .iter()
        .find(|candidate| normalize_path(Path::new(&candidate.path)) == normalized_chosen);
    if matched.is_none() {
        return Err(format!("{path} 不在本机可用的 dsh 列表里。"));
    }
    // 记录该路径的版本（优先 package.json 直读，其次命令行探测），便于直接在偏好文件里看出当前版本；
    // 探测不到时写 None，不影响路径选择与后续实时探测。
    pref.system_dsh_version = matched.and_then(|candidate| candidate.version.clone());
    pref.system_dsh_path = Some(normalized_chosen.to_string_lossy().into_owned());
    Ok(())
}


/// 校验内置 dsh 版本：版本号安全、目录存在且入口可执行。
pub(crate) fn apply_bundled_dsh_version(app: &AppHandle, pref: &mut RuntimePreference, version: &str) -> Result<(), String> {
    if !is_safe_package_version(version) {
        return Err("dsh 版本号无效。".to_string());
    }
    let dir = managed_dsh_version_paths(Some(app))
        .into_iter()
        .find(|(installed, _)| installed == version)
        .map(|(_, path)| path)
        .ok_or_else(|| format!("未安装 dsh {version}，无法切换。"))?;
    if !is_executable(&dsh_executable(&dir)) {
        return Err(format!("dsh {version} 的安装目录不完整，无法切换。"));
    }
    pref.dsh_version = Some(version.to_string());
    Ok(())
}


/// 设置页那张「运行用哪份 dsh」列表的唯一入口。
///
/// 列表里一行就是一次完整选择：`auto`（内置优先、缺失时用系统）、
/// 停止 Harness 是同步阻塞操作（taskkill /F /T 后 child.wait）。切换运行时的
/// async 命令若直接调用会占用 async worker，重启期间 IPC/窗口事件可能被卡住，
/// 表现为按钮转圈、关闭无响应。统一放到 blocking 线程池执行。
async fn stop_harness_off_async(app: &AppHandle) {
    let app = app.clone();
    let _ = tauri::async_runtime::spawn_blocking(move || {
        let state = app.state::<HarnessState>();
        stop_harness_inner(&app, &state);
    })
    .await;
}

/// `bundled:<version>`、`system:<path>`。一次调用同时写来源与具体那一份，
/// 只重启一次 Harness，省掉「先选来源、再去另一处选版本」的两步配置。
#[tauri::command]
pub async fn select_dsh_runtime(
    app: AppHandle,
    state: State<'_, HarnessState>,
    selection: String,
) -> Result<RuntimeStatus, String> {
    let mut pref = load_runtime_preference(&app);
    let (mode, kind) = match selection.split_once(':') {
        None => match selection.as_str() {
            "auto" => (RuntimeMode::Auto, None),
            other => return Err(format!("未知的运行时选择：{other}")),
        },
        Some((kind, value)) if !value.is_empty() => match kind {
            "bundled" => (RuntimeMode::Bundled, Some(("bundled", value))),
            "system" => (RuntimeMode::System, Some(("system", value))),
            other => return Err(format!("未知的运行时选择：{other}")),
        },
        Some(_) => return Err("运行时选择缺少版本或路径。".to_string()),
    };

    // 先校验再落盘：校验失败时偏好保持原样，正在跑的 Harness 也不动。
    match kind {
        Some(("bundled", version)) => apply_bundled_dsh_version(&app, &mut pref, version)?,
        Some(("system", path)) => apply_system_dsh_path(&app, &mut pref, path)?,
        _ => {}
    }
    let next = pref.with_mode(mode);
    save_runtime_preference(&app, &next)?;

    // 用户主动选择系统来源（含在系统来源下切换具体版本）是一次新的明确意图，
    // 重置「静默超时只自动回退一次」熔断，让这次选择仍享有一次自动兜底。
    if mode == RuntimeMode::System {
        state
            .hang_auto_fallback_used
            .store(false, Ordering::Release);
    }

    // 换了实际在跑的那一份就重启；没在跑则只记偏好。
    if snapshot(&state).running {
        state.stop_requested.store(true, Ordering::Release);
        stop_harness_off_async(&app).await;
        state.stop_requested.store(false, Ordering::Release);
        // 用户主动切换运行时：允许按开关自动回退一次。
        start_with_broken_runtime_recovery(&app, &state, true).await?;
    }
    Ok(runtime_status_snapshot(&app, &state))
}


/// 选定「系统 dsh」用哪一份；`None` = 回到自动（DSH_BIN → PATH 第一个）。
#[tauri::command]
pub async fn set_system_dsh_path(
    app: AppHandle,
    state: State<'_, HarnessState>,
    path: Option<String>,
) -> Result<RuntimeStatus, String> {
    let mut pref = load_runtime_preference(&app);
    let selecting = path.is_some();
    match path {
        Some(path) => apply_system_dsh_path(&app, &mut pref, &path)?,
        None => {
            pref.system_dsh_path = None;
            pref.system_dsh_version = None;
        }
    }
    save_runtime_preference(&app, &pref)?;
    // 手动选定一个系统路径：重置静默超时单次回退熔断（与 select_dsh_runtime 一致）。
    if selecting {
        state
            .hang_auto_fallback_used
            .store(false, Ordering::Release);
    }

    // 只有真的在跑系统那份时才需要重启；内置 / 自动模式下这只是一条备忘。
    let was_running = snapshot(&state).running && pref.effective_mode() == RuntimeMode::System;
    if was_running {
        state.stop_requested.store(true, Ordering::Release);
        stop_harness_off_async(&app).await;
        state.stop_requested.store(false, Ordering::Release);
        // 用户主动切换运行时：允许按开关自动回退一次。
        start_with_broken_runtime_recovery(&app, &state, true).await?;
    }
    Ok(runtime_status_snapshot(&app, &state))
}


/// 手动添加一个系统 dsh 可执行文件路径（独立 npm prefix、任意目录）。
///
/// 只写入本应用偏好的自定义候选列表，不修改 Windows 系统 PATH / DSH_BIN；
/// 添加后不会自动切换，用户在列表里点「使用」才会重启生效。
/// 校验一个 dsh 可执行文件并加入「自定义系统 dsh 路径」候选列表（规范化、去重、持久化）。
///
/// 手动浏览添加与 npm 安装到自定义目录后登记都走这里，保证两条入口行为一致。
/// 返回规范化后的可执行文件路径字符串。
fn register_custom_system_dsh(app: &AppHandle, exe: &Path) -> Result<String, String> {
    // 允许用户选择安装目录（根布局或版本父目录）；展开为具体的 dsh 入口。
    let expanded = expand_dsh_executables(exe);
    let chosen = match expanded.len() {
        0 => {
            return Err(format!(
                "{} 不是一个可执行的 dsh，或该目录下没有 node_modules/.bin/dsh。",
                exe.display()
            ));
        }
        1 => expanded.into_iter().next().unwrap(),
        _ => {
            return Err(
                "该目录下存在多个 dsh 版本，请直接选择具体版本目录里的 dsh.cmd。".to_string(),
            );
        }
    };
    if !is_executable(&chosen) {
        return Err(format!("{} 不是一个可执行的 dsh。", chosen.display()));
    }
    if is_managed_candidate(app, &chosen) {
        return Err("内置 dsh 请在「内置 dsh」分组里选择，不能作为系统路径添加。".to_string());
    }

    let normalized = normalize_path(&chosen);
    let path_str = normalized.to_string_lossy().into_owned();
    let mut pref = load_runtime_preference(app);
    let already = pref
        .custom_system_dsh_paths
        .iter()
        .any(|existing| normalize_path(Path::new(existing)) == normalized);
    if !already {
        pref.custom_system_dsh_paths.push(path_str.clone());
        save_runtime_preference(app, &pref)?;
    }
    Ok(path_str)
}

/// 手动添加一个系统 dsh：输入可以是具体可执行文件，也可以是安装目录。
///
/// 目录按「根布局 + 一层版本子目录」展开；命中多个版本时全部登记到候选列表，
/// 用户可在设置页逐行「使用 / 移除」，而不是被迫先在文件选择器里挑一个 .cmd。
/// 返回本次识别出的全部有效入口（含此前已登记的），供前端提示数量。
fn register_custom_system_dsh_entries(
    app: &AppHandle,
    input: &Path,
) -> Result<Vec<String>, String> {
    let expanded = expand_dsh_executables(input);
    if expanded.is_empty() {
        return Err(format!(
            "{} 不是一个可执行的 dsh，或该目录下没有 node_modules/.bin/dsh。",
            input.display()
        ));
    }

    let mut pref = load_runtime_preference(app);
    let mut registered = Vec::new();
    let mut skipped = Vec::new();
    let mut changed = false;

    for exe in expanded {
        if !is_executable(&exe) {
            skipped.push(format!("{} 不是可执行文件", exe.display()));
            continue;
        }
        if is_managed_candidate(app, &exe) {
            skipped.push("内置 dsh 请在「内置 dsh」分组里选择".to_string());
            continue;
        }

        let normalized = normalize_path(&exe);
        let path_str = normalized.to_string_lossy().into_owned();
        let already = pref
            .custom_system_dsh_paths
            .iter()
            .any(|existing| normalize_path(Path::new(existing)) == normalized);
        if !already {
            pref.custom_system_dsh_paths.push(path_str.clone());
            changed = true;
        }
        registered.push(path_str);
    }

    if registered.is_empty() {
        return Err(
            skipped
                .into_iter()
                .next()
                .unwrap_or_else(|| "没有可登记的系统 dsh。".to_string()),
        );
    }

    if changed {
        save_runtime_preference(app, &pref)?;
    }
    Ok(registered)
}

#[tauri::command]
pub async fn add_system_dsh_path(
    app: AppHandle,
    path: String,
) -> Result<Vec<String>, String> {
    let chosen = PathBuf::from(path.trim());
    register_custom_system_dsh_entries(&app, &chosen)
}

/// 从 npm 把指定版本安装到用户自选目录（`npm install --prefix <dir>`），
/// 安装完成后把生成的 dsh 可执行文件登记为「系统 dsh」候选。
///
/// 与手动添加路径一致：只写本应用偏好，不修改系统 PATH / DSH_BIN，也不自动切换或重启；
/// 用户在列表里点「使用」后才会重启生效。版本不做内置更新那套兼容区间限制，
/// 因此 rc / alpha 等预发布版本也能装。
#[tauri::command]
pub async fn install_system_dsh_to_dir(
    app: AppHandle,
    state: State<'_, HarnessState>,
    version: String,
    target_dir: String,
    registry_url: Option<String>,
) -> Result<String, String> {
    let version = version.trim().to_string();
    if !is_safe_package_version(&version) {
        return Err("dsh 版本号无效。".to_string());
    }
    let dir_input = target_dir.trim();
    if dir_input.is_empty() {
        return Err("请选择安装目录。".to_string());
    }

    // 相对路径按当前工作目录解析为绝对路径；目录可不存在（由 npm/我们创建），
    // 但若已存在且是文件则直接拒绝，避免 npm 报含糊的 ENOTDIR。
    let target = normalize_path(&PathBuf::from(dir_input));
    if target.exists() && !target.is_dir() {
        return Err("安装路径已存在且不是文件夹，请换一个目录。".to_string());
    }
    // 不允许装进应用自己的 runtime 数据目录（那里由内置版本/Node/npm 缓存托管）。
    let inside_managed_runtime = runtime_roots(Some(&app)).iter().any(|root| {
        target.starts_with(normalize_path(root))
    });
    if inside_managed_runtime {
        return Err("不能安装到应用内置运行时目录，请选择其他文件夹。".to_string());
    }

    // 与内置安装共用一把锁，避免两个 npm install 并发写同一缓存/进程。
    if state.runtime_installing.swap(true, Ordering::AcqRel) {
        return Err("另一个运行时安装正在进行，请等待完成。".to_string());
    }
    state.runtime_install_cancel.store(false, Ordering::Release);

    // npm install 是分钟级阻塞 IO。放到 blocking 线程池，避免占用 async worker
    // 导致安装期间 IPC/事件循环被挤占（表现为窗口关闭、面板按钮点不动、像假死）。
    let app_block = app.clone();
    let outcome = tauri::async_runtime::spawn_blocking(move || -> Result<String, String> {
        let state = app_block.state::<HarnessState>();

        let node_root = managed_node_root(Some(&app_block))
            .ok_or_else(|| "未找到内置 Node.js，请先在「运行时」里安装 Node.js。".to_string())?;

        fs::create_dir_all(&target)
            .map_err(|error| format!("创建安装目录失败：{error}"))?;

        // 安装前占用预检：目标目录里若有正在运行的 dsh/node，Windows 上 npm 会因文件锁
        // 报 EPERM/EBUSY，macOS/Linux 上也可能因脚本或依赖被占用而失败。
        // 提前给出可操作的错误，而不是让安装跑到一半失败。
        if let Some(image) = crate::winproc::any_process_under_dir(&target) {
            return Err(format!(
                "检测到该目录中的程序仍在运行（{image}）。请先在客户端停止 Harness 或切换到其他版本，再重新安装。"
            ));
        }

        // 前端未指定源时，用用户启用的第一个仓库（默认 npmmirror 优先、npmjs 兜底）。
        let registry = match registry_url.as_deref().map(str::trim).filter(|value| !value.is_empty()) {
            Some(url) => Some(url.to_string()),
            None => crate::npm::enabled_registries(&app_block)
                .ok()
                .and_then(|registries| registries.into_iter().next())
                .map(|registry| registry.url),
        };

        emit_runtime_progress(
            &app_block,
            &state,
            format!("正在从 npm 安装 dsh {version} 到 {}…", target.display()),
            Some(0.05),
            false,
            None,
        );

        install_dsh_package(
            &app_block,
            &state,
            &node_root,
            &target,
            &version,
            registry.as_deref(),
        )?;

        let exe = dsh_executable(&target);
        if !is_executable(&exe) {
            return Err("npm 安装已结束，但没有在该目录生成 dsh 可执行文件。".to_string());
        }
        // 用 package.json 的真实版本预热探测缓存，避免安装后列表刷新再跑挂起的 --version。
        if let Some(installed_version) = installed_dsh_version(&exe) {
            crate::dsh::seed_version_probe_cache(&exe, installed_version);
        }

        emit_runtime_progress(
            &app_block,
            &state,
            "安装完成，正在登记到系统 dsh 列表…".to_string(),
            Some(0.95),
            false,
            None,
        );
        let path_str = register_custom_system_dsh(&app_block, &exe)?;
        emit_runtime_progress(
            &app_block,
            &state,
            format!("dsh {version} 已安装到本地目录。"),
            Some(1.0),
            true,
            None,
        );
        Ok(path_str)
    })
    .await;

    state.runtime_installing.store(false, Ordering::Release);
    state.runtime_install_cancel.store(false, Ordering::Release);
    match outcome {
        Ok(result) => result,
        Err(error) => Err(format!("安装任务执行失败：{error}")),
    }
}

/// 请求取消当前正在进行的 npm 安装（内置安装与自定义目录安装共用同一标志）。
/// 实际终止由 install_dsh_package 的轮询在数百毫秒内完成。
#[tauri::command]
pub async fn cancel_install_runtime(state: State<'_, HarnessState>) -> Result<(), String> {
    state.runtime_install_cancel.store(true, Ordering::Release);
    Ok(())
}


/// 移除一个手动添加的系统 dsh 路径。
///
/// 若它正是当前选中项且 Harness 正以系统模式运行，移除后回退到自动探测并重启；
/// DSH_BIN / PATH / npm 全局等自动探测出来的路径不允许在这里删除（它们来自系统环境）。
#[tauri::command]
pub async fn remove_system_dsh_path(
    app: AppHandle,
    state: State<'_, HarnessState>,
    path: String,
) -> Result<RuntimeStatus, String> {
    let normalized = normalize_path(Path::new(path.trim()));
    let mut pref = load_runtime_preference(&app);
    pref.custom_system_dsh_paths
        .retain(|existing| normalize_path(Path::new(existing)) != normalized);

    let was_selected = pref
        .system_dsh_path
        .as_deref()
        .is_some_and(|selected| normalize_path(Path::new(selected)) == normalized);
    if was_selected {
        pref.system_dsh_path = None;
        pref.system_dsh_version = None;
    }
    save_runtime_preference(&app, &pref)?;

    let was_running = snapshot(&state).running
        && pref.effective_mode() == RuntimeMode::System
        && was_selected;
    if was_running {
        state.stop_requested.store(true, Ordering::Release);
        stop_harness_off_async(&app).await;
        state.stop_requested.store(false, Ordering::Release);
        // 用户主动切换运行时：允许按开关自动回退一次。
        start_with_broken_runtime_recovery(&app, &state, true).await?;
    }
    Ok(runtime_status_snapshot(&app, &state))
}


/// 切换内置 dsh 使用的版本（`None` = 跟随最高版本）。
///
/// 只写偏好并重启 Harness；来源仍是 system 时进程本来就不走内置那份，无需重启。
#[tauri::command]
pub async fn set_active_dsh_version(
    app: AppHandle,
    state: State<'_, HarnessState>,
    version: Option<String>,
) -> Result<RuntimeStatus, String> {
    let mut pref = load_runtime_preference(&app);
    if let Some(version) = &version {
        apply_bundled_dsh_version(&app, &mut pref, version)?;
    }
    pref.dsh_version = version;
    save_runtime_preference(&app, &pref)?;

    // 只有 bundled / auto 会跑内置那份；system 模式下切版本只影响下次切回来时用谁。
    let was_running = snapshot(&state).running && pref.effective_mode() != RuntimeMode::System;
    if was_running {
        state.stop_requested.store(true, Ordering::Release);
        stop_harness_off_async(&app).await;
        state.stop_requested.store(false, Ordering::Release);
        // 用户主动切换运行时：允许按开关自动回退一次。
        start_with_broken_runtime_recovery(&app, &state, true).await?;
    }
    Ok(runtime_status_snapshot(&app, &state))
}


/// 删除某个已安装版本；当前选中的版本与最后一个版本不允许删。
#[tauri::command]
pub fn remove_dsh_version(app: AppHandle, version: String) -> Result<Vec<DshVersionInfo>, String> {
    let paths = managed_dsh_version_paths(Some(&app));
    if paths.len() <= 1 {
        return Err("至少保留一个内置 dsh 版本。".to_string());
    }
    let active = active_managed_dsh_version(Some(&app));
    if active.as_deref() == Some(version.as_str()) {
        return Err("这是当前使用的版本，请先切换到别的版本再删除。".to_string());
    }
    let (_, directory) = paths
        .into_iter()
        .find(|(installed, _)| installed == &version)
        .ok_or_else(|| format!("未找到 dsh {version} 的安装目录。"))?;
    fs::remove_dir_all(&directory).map_err(|error| format!("删除 dsh {version} 失败：{error}"))?;
    Ok(collect_dsh_versions(&app))
}


// command(async)：runtime_status_snapshot 会探测 dsh/node 版本（可能起子进程、读目录），
// 同步在主线程执行会在切换后刷新状态时冻结窗口。
#[tauri::command(async)]
pub fn runtime_status(app: AppHandle, state: State<'_, HarnessState>) -> RuntimeStatus {
    runtime_status_snapshot(&app, &state)
}


#[tauri::command]
pub async fn install_runtime(
    app: AppHandle,
    state: State<'_, HarnessState>,
) -> Result<RuntimeStatus, String> {
    install_runtime_inner(&app, &state).await?;
    Ok(runtime_status_snapshot(&app, &state))
}


/// 系统/自定义 dsh 明确损坏（启动即退、入口模块缺失、无法执行）时的自动恢复入口。
///
/// 持久化把来源切到「自动」（`with_mode` 会保留用户选定的系统路径、内置版本锁定
/// 与自定义路径，用户之后可在设置里一键切回系统 dsh），随后优先复用/解压内置离线
/// 归档，本机没有可用托管版本时再联网安装。
///
/// 若用户已手动切到内置来源，则不覆盖其选择，只回当前状态。
/// 系统/自定义 dsh 明确损坏后的恢复核心：持久化切到「自动」，优先复用/解压离线
/// 内置归档或已装托管版本，缺失时再联网安装。供 Tauri 命令、启动重试与崩溃自愈
/// 守护共用。幂等：已是内置来源时直接返回；已有托管版本时安装步骤立即跳过。
pub(crate) async fn recover_system_runtime_inner(
    app: &AppHandle,
    state: &HarnessState,
    hang: bool,
) -> Result<RuntimeStatus, String> {
    let pref = load_runtime_preference(app);
    if pref.effective_mode() == RuntimeMode::Bundled {
        return Ok(runtime_status_snapshot(app, state));
    }

    let next = pref.with_mode(RuntimeMode::Auto);
    save_runtime_preference(app, &next)?;
    // hang=true 表示「进程活着但静默不就绪」（超时/锁/资源），与明确损坏的措辞区分，
    // 让用户知道这是启动卡住而非入口文件损坏。
    let recovering_text = if hang {
        "系统 dsh 启动超时或无响应，正在切换到自动来源并准备可用运行时（优先使用离线内置包）…"
    } else {
        "系统 dsh 无法运行，正在切换到自动来源并准备可用运行时（优先使用离线内置包）…"
    };
    emit_runtime_progress(
        app,
        state,
        recovering_text,
        Some(0.0),
        false,
        None,
    );

    // 已有托管版本时 install_runtime_inner 会立即返回（幂等），不会重复下载/解压；
    // 没有时才走离线 zip → 联网下载的兜底链路。
    install_runtime_inner(app, state).await?;

    emit_runtime_progress(
        app,
        state,
        "已切换到自动来源，正在使用可用的内置/已安装运行时。",
        Some(1.0),
        true,
        None,
    );
    Ok(runtime_status_snapshot(app, state))
}

#[tauri::command(async)]
pub async fn recover_system_runtime(
    app: AppHandle,
    state: State<'_, HarnessState>,
) -> Result<RuntimeStatus, String> {
    // 前端兜底恢复（后端恢复失败后）不区分具体原因，按通用「无法运行」文案处理。
    recover_system_runtime_inner(&app, &state, false).await
}


#[cfg(test)]
mod tests {
    use super::{
        dsh_executable, directory_size, extract_runtime_archive_blocking, hidden_command,
        is_safe_archive_name, node_executable, BundledRuntimeManifest, RuntimePreference,
    };
    use crate::models::RuntimeMode;
    use std::fs;
    use std::path::Path;

    #[test]
    fn runtime_preference_keeps_pinned_version_when_switching_mode() {
        // 切来源（内置 → 系统 → 自动）不该把用户选定的版本清掉：
        // 清掉会让「系统 dsh 用一阵再切回内置」时悄悄跳到最高版本。
        let base = RuntimePreference {
            prefer_bundled: false,
            mode: RuntimeMode::System,
            dsh_version: Some("0.2.2-rc.5".to_string()),
            system_dsh_path: Some(r"C:\Users\tester\AppData\Roaming\npm\dsh.cmd".to_string()),
            system_dsh_version: Some("0.2.2-rc.5".to_string()),
            custom_system_dsh_paths: vec![r"C:\dsh-versions\0.2.2\dsh.cmd".to_string()],
            auto_fallback_on_broken: true,
            auto_fallback_on_hang: true,
            retry_on_startup_hang: true,
        };
        let bundled = base.with_mode(RuntimeMode::Bundled);
        assert_eq!(bundled.mode, RuntimeMode::Bundled);
        assert!(bundled.prefer_bundled);
        assert_eq!(bundled.dsh_version.as_deref(), Some("0.2.2-rc.5"));
        // 选过的系统路径同样要留着：内置/系统两侧的选择互不覆盖。
        assert_eq!(
            bundled.system_dsh_path.as_deref(),
            Some(r"C:\Users\tester\AppData\Roaming\npm\dsh.cmd")
        );
        // 系统版本留痕字段同样要在切换来源时保留。
        assert_eq!(bundled.system_dsh_version.as_deref(), Some("0.2.2-rc.5"));

        let auto = bundled.with_mode(RuntimeMode::Auto);
        assert_eq!(auto.mode, RuntimeMode::Auto);
        assert!(!auto.prefer_bundled);
        assert_eq!(auto.dsh_version.as_deref(), Some("0.2.2-rc.5"));
    }

    #[test]
    fn runtime_preference_round_trips_pinned_version() {
        let pref = RuntimePreference {
            prefer_bundled: true,
            mode: RuntimeMode::Bundled,
            dsh_version: Some("0.2.3-alpha.4".to_string()),
            system_dsh_path: None,
            system_dsh_version: None,
            custom_system_dsh_paths: Vec::new(),
            auto_fallback_on_broken: true,
            auto_fallback_on_hang: true,
            retry_on_startup_hang: true,
        };
        let json = serde_json::to_string(&pref).unwrap();
        assert!(json.contains("dsh_version"));
        let parsed: RuntimePreference = serde_json::from_str(&json).unwrap();
        assert_eq!(parsed.mode, RuntimeMode::Bundled);
        assert_eq!(parsed.dsh_version.as_deref(), Some("0.2.3-alpha.4"));

        // 旧配置没有 dsh_version 字段时按「不锁定」解析，不能报错。
        let legacy: RuntimePreference =
            serde_json::from_str(r#"{"prefer_bundled":false,"mode":"system"}"#).unwrap();
        assert!(legacy.dsh_version.is_none());
        assert_eq!(legacy.mode, RuntimeMode::System);
        // 旧配置没有这些开关时默认都开启，保持历史行为。
        assert!(legacy.auto_fallback_on_broken);
        assert!(legacy.auto_fallback_on_hang);
        assert!(legacy.retry_on_startup_hang);

        // 显式关闭时必须能解析为 false（各开关相互独立）。
        let disabled: RuntimePreference = serde_json::from_str(
            r#"{"mode":"system","auto_fallback_on_broken":false,"auto_fallback_on_hang":false,"retry_on_startup_hang":false}"#,
        )
        .unwrap();
        assert!(!disabled.auto_fallback_on_broken);
        assert!(!disabled.auto_fallback_on_hang);
        assert!(!disabled.retry_on_startup_hang);
    }

    #[test]
    fn directory_size_sums_nested_files() {
        let root = std::env::temp_dir().join(format!("dsh-size-{}", std::process::id()));
        let nested = root.join("a/b");
        fs::create_dir_all(&nested).unwrap();
        fs::write(root.join("one.bin"), vec![0u8; 1024]).unwrap();
        fs::write(nested.join("two.bin"), vec![0u8; 2048]).unwrap();
        assert_eq!(directory_size(&root), 3072);
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn archive_name_rejects_path_traversal() {
        assert!(is_safe_archive_name("runtime.zip"));
        assert!(is_safe_archive_name("dsh-0.2.3.zip"));
        assert!(!is_safe_archive_name(""));
        assert!(!is_safe_archive_name(".."));
        assert!(!is_safe_archive_name("../runtime.zip"));
        assert!(!is_safe_archive_name(r"..\runtime.zip"));
        assert!(!is_safe_archive_name("sub/runtime.zip"));
        assert!(!is_safe_archive_name("a\\b.zip"));
    }

    #[test]
    fn bundled_manifest_accepts_archive_fields_and_legacy_shape() {
        let full: BundledRuntimeManifest = serde_json::from_str(
            r#"{
                "dsh_version": "0.2.3-alpha.4",
                "node_version": "24.23.0",
                "platform": "win",
                "arch": "x64",
                "archive": "runtime.zip",
                "archive_size": 12345,
                "archive_sha256": "abc"
            }"#,
        )
        .unwrap();
        assert_eq!(full.archive, "runtime.zip");
        assert_eq!(full.archive_size, 12345);
        assert_eq!(full.archive_sha256, "abc");

        // 旧版散文件 manifest 没有 archive 字段：反序列化必须成功并给空串/0，
        // 由安装逻辑据此回退联网，而不是让整个 manifest 解析失败。
        let legacy: BundledRuntimeManifest = serde_json::from_str(
            r#"{"dsh_version":"0.2.2-rc.5","node_version":"24.23.0"}"#,
        )
        .unwrap();
        assert_eq!(legacy.archive, "");
        assert_eq!(legacy.archive_size, 0);
        assert_eq!(legacy.archive_sha256, "");
    }

    // 端到端解压验证：需要本地已生成 resources/bundled-runtime/runtime.zip
    // （数百 MB）。默认不运行，避免拖慢常规测试；手动执行：
    //   cargo test --lib --features tauri/custom-protocol -- --ignored extracts_real
    #[test]
    #[ignore = "需要本地 runtime.zip，且会解压数百 MB"]
    fn extracts_real_bundled_archive_and_finds_executables() {
        let resource_dir = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("resources")
            .join("bundled-runtime");
        let archive = resource_dir.join("runtime.zip");
        if !archive.is_file() {
            eprintln!("跳过：未找到 {}", archive.display());
            return;
        }
        let manifest: BundledRuntimeManifest =
            serde_json::from_str(&fs::read_to_string(resource_dir.join("manifest.json")).unwrap())
                .unwrap();

        let tmp = std::env::temp_dir().join(format!("dsh-zip-e2e-{}", std::process::id()));
        let _ = fs::remove_dir_all(&tmp);
        fs::create_dir_all(&tmp).unwrap();

        extract_runtime_archive_blocking(&archive, &tmp).expect("系统解压 runtime.zip 失败");

        let node_dir = tmp.join("node").join(&manifest.node_version);
        let dsh_dir = tmp.join("dsh").join(&manifest.dsh_version);
        let node_exe = node_executable(&node_dir);
        let dsh_cmd = dsh_executable(&dsh_dir);
        assert!(node_exe.is_file(), "解压后缺少 node.exe：{}", node_exe.display());
        assert!(dsh_cmd.is_file(), "解压后缺少 dsh 启动脚本：{}", dsh_cmd.display());

        // 实际执行 dsh --version，确认解压产物可运行。Windows 下 dsh 是 .cmd，
        // 需经 cmd /C；并把解压出的 Node 目录放到 PATH 最前，避免 shim 找到系统 Node。
        let mut command: std::process::Command;
        #[cfg(windows)]
        {
            command = hidden_command("cmd");
            command
                .arg("/C")
                .arg(&dsh_cmd)
                .arg("--version")
                .current_dir(&dsh_dir);
            if let Some(node_bin) = node_exe.parent() {
                let mut path = std::ffi::OsString::from(node_bin);
                path.push(";");
                if let Some(existing) = std::env::var_os("PATH") {
                    path.push(existing);
                }
                command.env("PATH", path);
            }
        }
        #[cfg(not(windows))]
        {
            command = hidden_command(&dsh_cmd);
            command.arg("--version").current_dir(&dsh_dir);
        }

        match command.output() {
            Ok(out) => {
                let stdout = String::from_utf8_lossy(&out.stdout);
                assert!(
                    out.status.success() && !stdout.trim().is_empty(),
                    "dsh --version 未成功：status={:?} stdout={} stderr={}",
                    out.status,
                    stdout,
                    String::from_utf8_lossy(&out.stderr)
                );
                eprintln!("解压归档 dsh --version => {}", stdout.trim());
            }
            Err(error) => panic!("无法运行 dsh 启动脚本：{error}"),
        }

        let _ = fs::remove_dir_all(&tmp);
    }
}
