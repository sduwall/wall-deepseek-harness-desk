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

pub(crate) fn legacy_runtime_root() -> Option<PathBuf> {
    home_directory().map(|home| {
        if cfg!(target_os = "macos") {
            home.join("Library/Application Support/DeepSeek Harness Desk/runtime")
        } else if cfg!(windows) {
            env::var_os("APPDATA")
                .map(PathBuf::from)
                .unwrap_or_else(|| home.join("AppData/Roaming"))
                .join("DeepSeek Harness Desk/runtime")
        } else {
            home.join(".local/share/DeepSeek Harness Desk/runtime")
        }
    })
}


pub(crate) fn application_runtime_root(app: &AppHandle) -> Option<PathBuf> {
    app.path()
        .app_data_dir()
        .ok()
        .map(|path| path.join("runtime"))
}


pub(crate) fn runtime_roots(app: Option<&AppHandle>) -> Vec<PathBuf> {
    let mut roots = Vec::new();
    if let Some(root) = legacy_runtime_root() {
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
        .or_else(|| home_directory().map(|home| home.join(".deepseek-harness-desk/runtime")))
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
    // 版本字段此时也应如实反映：bundled 用托管版本号，非 bundled 用探测到的 dsh 版本。
    let version = if managed {
        managed_dsh_version(Some(app))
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


/// 运行 `<node> --version`，解析形如 `v24.19.0` 的输出为 `24.19.0`。
fn probe_node_version(node: &Path) -> Option<String> {
    let mut command = hidden_command(node);
    command.arg("--version");
    apply_no_window(&mut command);
    let output = command.output().ok()?;
    if !output.status.success() {
        return None;
    }
    let text = String::from_utf8_lossy(&output.stdout);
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
    let client = download_http_client("DeepSeek Harness Desk")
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
    let output = command
        .current_dir(dsh_staging)
        .env("PATH", runtime_node_path(node_root))
        .env("npm_config_cache", &npm_cache)
        .env("NPM_CONFIG_CACHE", &npm_cache)
        .output()
        .map_err(|error| format!("执行 npm 安装失败：{error}"))?;

    for (stream, bytes) in [("stdout", &output.stdout), ("stderr", &output.stderr)] {
        for line in String::from_utf8_lossy(bytes).lines() {
            let line = line.trim();
            if !line.is_empty() {
                emit_runtime_progress(app, state, format!("npm: {line}"), None, false, None);
            }
        }
        if !bytes.is_empty() {
            emit_log(
                app,
                &state.logs,
                &format!("runtime-{stream}"),
                String::from_utf8_lossy(bytes).trim().to_string(),
            );
        }
    }

    if output.status.success() {
        return Ok(());
    }
    let details = String::from_utf8_lossy(&output.stderr)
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
            output.status.code()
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
            install_dsh_package(app, state, &node_root, &dsh_staging, &dsh_version)?;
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


// ============ 运行时来源偏好（设置页「运行时来源」三选一）============

/// 偏好文件名：与 update.json 同级，单独存放，避免互相覆盖。
const RUNTIME_PREFERENCE_FILE: &str = "runtime-preference.json";

/// 运行时来源偏好在后端的结构。
///
/// `mode` 是用户真正选择的来源；`prefer_bundled` 只保留给旧配置（历史版本
/// 只有一个布尔开关）——读到 `prefer_bundled: true` 且没有 `mode` 时按
/// `bundled` 处理，写入时两者始终保持一致。
#[derive(Serialize, Deserialize, Clone, Debug, Default)]
pub(crate) struct RuntimePreference {
    #[serde(default)]
    pub(crate) prefer_bundled: bool,
    #[serde(default)]
    pub(crate) mode: RuntimeMode,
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

    /// 由模式生成一份自洽的偏好（prefer_bundled 是 mode 的派生）。
    fn from_mode(mode: RuntimeMode) -> RuntimePreference {
        RuntimePreference {
            prefer_bundled: mode == RuntimeMode::Bundled,
            mode,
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

/// 写入偏好并立即返回最新值。
fn save_runtime_preference(app: &AppHandle, pref: &RuntimePreference) -> Result<(), String> {
    let path = runtime_preference_path(app)?;
    let json = serde_json::to_string_pretty(pref)
        .map_err(|error| format!("序列化运行时偏好失败：{error}"))?;
    fs::write(&path, format!("{json}\n"))
        .map_err(|error| format!("写入运行时偏好失败：{error}"))
}

#[tauri::command]
pub fn get_runtime_preference(app: AppHandle) -> RuntimePreference {
    let pref = load_runtime_preference(&app);
    RuntimePreference::from_mode(pref.effective_mode())
}

/// 写入运行时来源。`mode` 是新的三选一（auto / bundled / system）；
/// `preferBundled` 仅为兼容旧前端，`mode` 缺省时才生效。
#[tauri::command]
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
    let pref = RuntimePreference::from_mode(next);
    save_runtime_preference(&app, &pref)?;
    Ok(pref)
}


#[tauri::command]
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

