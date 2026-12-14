#![allow(unused_imports)] // 兄弟模块 glob 导入属有意设计，未用到的不产生告警
use crate::prelude::*;

use crate::config::*;
use crate::models::*;
use crate::net::*;
use crate::version::*;
use crate::util::*;
use crate::dsh::*;
use crate::runtime::*;
use crate::window::*;
use crate::platform::*;
use crate::tray::*;
use crate::cloud::{cloud_post_optional, load_cloud_config, new_message_id, CloudConfig};

#[derive(Deserialize, Debug)]
pub(crate) struct NpmMetadata {
    #[serde(rename = "dist-tags")]
    pub(crate) dist_tags: NpmDistTags,
    /// 已发布的全部版本号。只用来做兼容过滤与「有更新但不兼容」的提示，
    /// 版本对象本身不读（用 npm 的精简元数据，这里也只是一个空壳对象）。
    #[serde(default)]
    pub(crate) versions: serde_json::Map<String, serde_json::Value>,
}


#[derive(Deserialize, Debug)]
pub(crate) struct NpmDistTags {
    pub(crate) latest: Option<String>,
    pub(crate) next: Option<String>,
}

/// 管控端安装包元数据（与 dsh-manager `AppPackageVO` 对齐）。
/// 这是「云端主源」的唯一契约：只信服务端下发的摘要与相对下载路径，
/// 客户端不做文件名猜平台、不执行未校验的文件。
#[derive(Deserialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
pub(crate) struct CloudAppPackage {
    #[serde(default)]
    pub(crate) version: String,
    #[serde(default)]
    pub(crate) os: String,
    #[serde(default)]
    pub(crate) arch: String,
    #[serde(default)]
    pub(crate) file_name: String,
    #[serde(default)]
    pub(crate) file_size: u64,
    #[serde(default)]
    pub(crate) sha256: String,
    #[serde(default)]
    pub(crate) download_path: String,
    #[serde(default)]
    pub(crate) notes: Option<String>,
    #[serde(default)]
    pub(crate) mandatory: bool,
}

/// 一次更新检查解析出的下载计划。检查与安装各自重新 resolve，
/// 保证安装时用的版本/摘要与用户看到的一致，也避免把 GithubAsset 塞进全局状态。
pub(crate) enum AppUpdatePlan {
    Cloud(CloudAppPackage),
    Release(GithubRelease),
    None,
}

const CLOUD_APP_PACKAGE_LATEST: &str = "/api/v1/client/app-package/latest";
const CLOUD_APP_PACKAGE_DOWNLOAD_PREFIX: &str = "/api/v1/client/app-package/download/";
const MAX_CLOUD_APP_PACKAGE_SIZE: u64 = 512 * 1024 * 1024;


#[derive(Serialize, Clone, Debug)]
pub(crate) struct RuntimeProgress {
    pub(crate) message: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) fraction: Option<f64>,
    pub(crate) done: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) error: Option<String>,
}


pub(crate) fn emit_update_progress<R: Runtime>(
    app: &AppHandle<R>,
    message: impl Into<String>,
    fraction: Option<f64>,
    done: bool,
    error: Option<String>,
) {
    let _ = app.emit(
        "update-progress",
        UpdateProgress {
            message: message.into(),
            fraction,
            done,
            error,
        },
    );
}


pub fn is_retryable_download_error(error: &str) -> bool {
    [
        "error decoding response body",
        "error reading a body",
        "unexpected end of file",
        "connection reset",
        "connection closed",
        "timed out",
        "error sending request",
    ]
    .iter()
    .any(|fragment| error.to_ascii_lowercase().contains(fragment))
}


/// 为更新源请求附加鉴权：Gitee 用 query `access_token`（附件下载 302 跳转
/// 到对象存储时，令牌只作用于 gitee.com 这一跳，不会被带到 OSS）；
/// GitHub 用 `Authorization: Bearer` 头。
pub(crate) fn attach_update_auth(
    request: reqwest::RequestBuilder,
    cfg: &UpdateSourceConfig,
) -> reqwest::RequestBuilder {
    if cfg.access_token.is_empty() {
        return request;
    }
    if cfg.is_gitee() {
        request.query(&[("access_token", &cfg.access_token)])
    } else {
        request.bearer_auth(&cfg.access_token)
    }
}


/// 从更新源错误响应体中提取可读细节：Gitee / GitHub API 的错误体都是
/// `{"message": "..."}`。取不到时返回 None（调用方退回通用文案）。
/// 典型场景：Gitee 令牌过期时返回 `401 Unauthorized: Access token is expired`，
/// 直接透传可让用户立刻知道是令牌问题，而不是只看到裸 401 自己猜。
pub fn update_error_detail(body: &str) -> Option<String> {
    let body = body.trim();
    if body.is_empty() {
        return None;
    }
    let message = serde_json::from_str::<serde_json::Value>(body)
        .ok()
        .and_then(|value| value.get("message")?.as_str().map(str::to_string));
    let message = match message {
        Some(message) => message,
        // 非 JSON 错误体（如代理/网关返回的 HTML）才退回原文；
        // 能解析成 JSON 却没有 message 字段时直接返回 None，避免把
        // `{"error":"..."}` 这类无信息体透传给用户。
        None => {
            if body.starts_with('{') {
                return None;
            }
            body.to_string()
        }
    };
    // 折叠空白，避免把多行 HTML/堆栈原样塞进 UI 状态行。
    let message = message.split_whitespace().collect::<Vec<_>>().join(" ");
    if message.is_empty() {
        return None;
    }
    // 防御性截断：错误体不可信，限制长度。
    Some(message.chars().take(120).collect())
}


pub(crate) async fn fetch_latest_release(cfg: &UpdateSourceConfig) -> Result<GithubRelease, String> {
    let user_agent = format!("Wall Harness Desk/{APP_VERSION}");
    let client = outbound_http_client(Duration::from_secs(20), &user_agent, false)
        .map_err(|error| format!("创建更新检查客户端失败：{error}"))?;
    // Gitee 没有 `/releases/latest` 端点（GitHub 独有），需拉取 `/releases` 列表并取最新正式发布；
    // GitHub 仍走 `/releases/latest` 快捷端点。
    let releases_url = if cfg.is_gitee() {
        format!("{}/{}/{}/releases", cfg.api_base(), cfg.owner, cfg.repo)
    } else {
        cfg.releases_latest_url()
    };
    let request = attach_update_auth(
        client
            .get(releases_url)
            .header("Accept", "application/json"),
        cfg,
    );
    let response = request
        .send()
        .await
        // 只带 reqwest 的外层文案时，用户只能看到「error sending request」，
        // 分不清是 DNS、代理还是 TLS 出问题；拼上 cause 链后才能对着日志排查。
        .map_err(|error| format!("检查 App 更新失败：{}", describe_request_error(&error)))?;
    if !response.status().is_success() {
        let status = response.status();
        let body = response.text().await.unwrap_or_default();
        return Err(match update_error_detail(&body) {
            Some(detail) => format!(
                "更新源返回 HTTP {status}：{detail}（请检查仓库是否存在、私人令牌权限与有效期）"
            ),
            None => format!(
                "更新源返回 HTTP {status}（请检查仓库是否存在、私人令牌权限与有效期）"
            ),
        });
    }
    if cfg.is_gitee() {
        let releases: Vec<GithubRelease> = response
            .json()
            .await
            .map_err(|error| format!("解析 App 更新信息失败：{error}"))?;
        // Gitee 列表排序不可靠（实测并非严格按创建时间倒序），按 tag 版本号取
        // 最新的正式发布（过滤草稿与预发布）。
        let mut latest: Option<GithubRelease> = None;
        for release in releases.into_iter().filter(|r| !r.draft && !r.prerelease) {
            let newer = latest
                .as_ref()
                .map_or(true, |current: &GithubRelease| {
                    is_newer_version(&release_version(&release), &release_version(current))
                });
            if newer {
                latest = Some(release);
            }
        }
        let mut latest =
            latest.ok_or_else(|| "更新源没有可用的正式发布（均为草稿或预发布）".to_string())?;
        // Gitee 的 release 对象不带 html_url，按仓库与 tag 构造发行版页面 URL。
        if latest.html_url.is_empty() {
            latest.html_url = format!(
                "https://gitee.com/{}/{}/releases/{}",
                cfg.owner, cfg.repo, latest.tag_name
            );
        }
        Ok(latest)
    } else {
        response
            .json::<GithubRelease>()
            .await
            .map_err(|error| format!("解析 App 更新信息失败：{error}"))
    }
}


/// 当前运行平台（与管控端上传时的 os / arch 取值一致，来自 Rust 常量）。
pub fn current_platform() -> (&'static str, &'static str) {
    (env::consts::OS, env::consts::ARCH)
}

/// 只接受服务端下发的相对下载路径，防止元数据被篡改成第三方绝对地址（SSRF）。
pub fn valid_cloud_download_path(path: &str) -> bool {
    path.starts_with(CLOUD_APP_PACKAGE_DOWNLOAD_PREFIX)
        && !path.contains("://")
        && !path.contains('?')
        && !path.contains('#')
        && !path.contains('\\')
        && path.len() < 256
}

/// 平台二次校验：服务端已按 os/arch 过滤，客户端再挡一次错配包，
/// 避免元数据被误配成其它平台的安装程序后被拉起。
pub(crate) fn cloud_package_matches_platform(pkg: &CloudAppPackage) -> bool {
    let (os, arch) = current_platform();
    let os_ok = pkg.os.is_empty() || pkg.os.eq_ignore_ascii_case(os);
    let arch_ok = pkg.arch.is_empty()
        || pkg.arch.eq_ignore_ascii_case(arch)
        || pkg.arch.eq_ignore_ascii_case("universal");
    os_ok && arch_ok
}

/// 把云端包元数据映射成前端已在用的 AppUpdateStatus，横幅/设置页零改动即可复用。
pub(crate) fn cloud_package_status(pkg: &CloudAppPackage) -> AppUpdateStatus {
    let latest = pkg.version.trim().trim_start_matches(['v', 'V']).to_string();
    let newer = is_newer_version(&latest, APP_VERSION);
    let usable = !pkg.file_name.is_empty()
        && !pkg.sha256.is_empty()
        && valid_cloud_download_path(&pkg.download_path)
        && cloud_package_matches_platform(pkg);
    let mandatory = if pkg.mandatory { " · 强制更新" } else { "" };
    let (available, status) = if !newer {
        (false, format!("已是最新版本 {APP_VERSION}"))
    } else if !usable {
        (false, format!("云端新版本 {latest} 缺少安装包或校验信息"))
    } else {
        (true, format!("发现新版本 {latest}（管控端分发）{mandatory}"))
    };
    let latest_version = if newer {
        Some(latest)
    } else {
        Some(APP_VERSION.to_string())
    };
    AppUpdateStatus {
        configured: true,
        current_version: APP_VERSION.to_string(),
        latest_version,
        available,
        status,
        source: "cloud".to_string(),
        release_url: None,
        download_url: Some(pkg.download_path.clone()),
        asset_name: Some(pkg.file_name.clone()),
        notes: pkg.notes.clone(),
    }
}

/// 云端主源：向 dsh-manager 查询本平台最新已发布包。
/// 任何失败（未配置 / 网络 / 无包 / 解析失败）都静默降级为 None，交给 Release 兜底，
/// 不让云端故障把原有的更新链路一起拖垮。
pub(crate) async fn fetch_cloud_app_package(app: &AppHandle) -> Option<CloudAppPackage> {
    let cfg = load_cloud_config(app);
    if cfg.base_url.trim().is_empty() {
        return None;
    }
    let (os, arch) = current_platform();
    let body = serde_json::json!({ "os": os, "arch": arch });
    match cloud_post_optional::<CloudAppPackage>(&cfg, CLOUD_APP_PACKAGE_LATEST, body).await {
        Ok(Some(pkg)) if !pkg.version.trim().is_empty() => Some(pkg),
        _ => None,
    }
}

/// 云端主源 + Release 兜底：命中云端新版本时直接短路，不再请求上游仓库；
/// 云端无更新或不可用时才查 Gitee / GitHub，并取两者中版本更高者。
pub(crate) async fn resolve_app_update(
    app: &AppHandle,
) -> Result<(AppUpdateStatus, AppUpdatePlan), String> {
    let cloud = fetch_cloud_app_package(app).await;
    if let Some(pkg) = &cloud {
        let status = cloud_package_status(pkg);
        if status.available {
            return Ok((status, AppUpdatePlan::Cloud(pkg.clone())));
        }
    }
    let release_cfg = load_update_source_config(app);
    if let Some(cfg) = &release_cfg {
        match fetch_latest_release(cfg).await {
            Ok(release) => {
                let upstream_version = release_version(&release);
                if let Some(pkg) = &cloud {
                    let cloud_status = cloud_package_status(pkg);
                    if is_newer_version(
                        cloud_status.latest_version.as_deref().unwrap_or_default(),
                        &upstream_version,
                    ) {
                        return Ok((cloud_status, AppUpdatePlan::Cloud(pkg.clone())));
                    }
                }
                let status = app_update_status(&release);
                return Ok((status, AppUpdatePlan::Release(release)));
            }
            Err(error) => {
                if let Some(pkg) = &cloud {
                    return Ok((cloud_package_status(pkg), AppUpdatePlan::Cloud(pkg.clone())));
                }
                // 自动检查（启动 / 定时）失败时前端不再弹通知，这里必须留一份日志，
                // 否则「为什么没检查到更新」事后完全查不到。带上 cause 链便于定位代理/DNS。
                crate::report_queue::client_log(
                    app,
                    "WARN",
                    &format!("检查 App 更新失败：{error}（更新源：{}）", cfg.repo),
                );
                return Err(error);
            }
        }
    }
    if let Some(pkg) = cloud {
        return Ok((cloud_package_status(&pkg), AppUpdatePlan::Cloud(pkg)));
    }
    Ok((disabled_app_update_status(), AppUpdatePlan::None))
}


pub fn platform_app_asset<'a>(release: &'a GithubRelease) -> Option<&'a GithubAsset> {
    let asset = |predicate: &dyn Fn(&str) -> bool| {
        release
            .assets
            .iter()
            .find(|asset| predicate(&asset.name.to_ascii_lowercase()))
    };

    #[cfg(target_os = "macos")]
    {
        #[cfg(target_arch = "aarch64")]
        let architecture_asset = asset(&|name| name.ends_with("_aarch64.app.tar.gz"));
        #[cfg(target_arch = "x86_64")]
        let architecture_asset = asset(&|name| name.ends_with("_x64.app.tar.gz"));

        architecture_asset
            .or_else(|| asset(&|name| name.ends_with("_universal.app.tar.gz")))
            .or_else(|| asset(&|name| name.ends_with(".app.tar.gz")))
            .or_else(|| asset(&|name| name.ends_with(".dmg")))
    }
    #[cfg(target_os = "windows")]
    {
        asset(&|name| name.ends_with(".exe") && name.contains("setup"))
            .or_else(|| asset(&|name| name.ends_with(".msi")))
    }
    #[cfg(target_os = "linux")]
    {
        asset(&|name| name.ends_with(".appimage")).or_else(|| asset(&|name| name.ends_with(".deb")))
    }
    #[cfg(not(any(target_os = "macos", target_os = "windows", target_os = "linux")))]
    {
        let _ = asset;
        None
    }
}


pub(crate) fn app_update_status(release: &GithubRelease) -> AppUpdateStatus {
    let latest_version = release_version(release);
    let asset = platform_app_asset(release);
    if !is_newer_version(&latest_version, APP_VERSION) {
        return AppUpdateStatus {
            configured: true,
            current_version: APP_VERSION.to_string(),
            latest_version: Some(APP_VERSION.to_string()),
            available: false,
            status: format!("已是最新版本 {APP_VERSION}"),
            source: "release".to_string(),
            release_url: Some(release.html_url.clone()),
            download_url: asset.map(|asset| asset.browser_download_url.clone()),
            asset_name: asset.map(|asset| asset.name.clone()),
            notes: release.body.clone(),
        };
    }

    let (available, status) = if asset.is_some() {
        (true, format!("发现新版本 {latest_version}"))
    } else {
        (
            false,
            format!("发现新版本 {latest_version}，但暂无当前系统安装包"),
        )
    };
    AppUpdateStatus {
        configured: true,
        current_version: APP_VERSION.to_string(),
        latest_version: Some(latest_version),
        available,
        status,
        source: "release".to_string(),
        release_url: Some(release.html_url.clone()),
        download_url: asset.map(|asset| asset.browser_download_url.clone()),
        asset_name: asset.map(|asset| asset.name.clone()),
        notes: release.body.clone(),
    }
}


/// 双源更新（P1b）的源列表：始终 [主源]，当 `mirror` 为合法 https 基址时追加
/// [备用源]。主源失败且存在备用源时由 `download_update_asset` 自动切换回退。
/// 抽成纯函数便于单测验证选择顺序，不改变运行时行为。
pub fn update_source_urls(cfg: &UpdateSourceConfig, asset: &GithubAsset) -> Vec<String> {
    let mut sources = vec![asset.browser_download_url.clone()];
    if let Some(mirror) = cfg.mirror_asset_url(asset) {
        sources.push(mirror);
    }
    sources
}


pub async fn download_update_asset<R: Runtime>(
    app: &AppHandle<R>,
    cfg: &UpdateSourceConfig,
    asset: &GithubAsset,
    destination: &Path,
) -> Result<(), String> {
    // 双源更新：主源 + 可选备用源（mirror）。任一源下载成功并通过校验即返回；
    // 主源失败且存在备用源时自动切换回退，提升弱网 / 单源故障时的更新韧性。
    let sources = update_source_urls(cfg, asset);
    let mut last_error: Option<String> = None;
    for (index, url) in sources.iter().enumerate() {
        // 单源内最多重试一次：仅当错误属于可重试的瞬断类时回退重试，
        // 避免把不可恢复的 HTTP 错误（如 404）误判为瞬断反复拉起。
        let mut source_error: Option<String> = None;
        for attempt in 0..2 {
            match download_update_asset_from(app, cfg, asset, destination, url).await {
                Ok(()) => {
                    if index > 0 {
                        emit_update_progress(app, "已通过备用源完成下载。", Some(0.9), false, None);
                    }
                    return Ok(());
                }
                Err(error) if attempt == 0 && is_retryable_download_error(&error) => {
                    source_error = Some(error.clone());
                    let _ = fs::remove_file(destination);
                    emit_update_progress(app, "下载连接中断，正在重新尝试…", Some(0.05), false, None);
                }
                Err(error) => {
                    source_error = Some(error);
                    break;
                }
            }
        }
        last_error = source_error;
        if index + 1 < sources.len() {
            let _ = fs::remove_file(destination);
            emit_update_progress(
                app,
                "主下载源失败，正在切换备用源…",
                Some(0.05),
                false,
                None,
            );
        }
    }
    Err(last_error.unwrap_or_else(|| "下载 App 更新失败。".to_string()))
}


pub(crate) async fn download_update_asset_from<R: Runtime>(
    app: &AppHandle<R>,
    cfg: &UpdateSourceConfig,
    asset: &GithubAsset,
    destination: &Path,
    url: &str,
) -> Result<(), String> {
    emit_update_progress(app, "正在下载 App 更新…", Some(0.05), false, None);
    let user_agent = format!("Wall Harness Desk/{APP_VERSION}");
    let client = outbound_http_client(Duration::from_secs(300), &user_agent, true)
        .map_err(|error| format!("创建 App 下载客户端失败：{error}"))?;
    let request = attach_update_auth(
        client
            .get(url)
            .header("Accept", "application/octet-stream")
            .header("Accept-Encoding", "identity"),
        cfg,
    );
    let response = request
        .send()
        .await
        .map_err(|error| format!("下载 App 更新失败：{error}"))?;
    if !response.status().is_success() {
        return Err(format!("下载 App 更新失败（HTTP {}）", response.status()));
    }
    let total = response.content_length().or(asset.size);
    let mut response = response;
    let mut file =
        fs::File::create(destination).map_err(|error| format!("创建 App 更新文件失败：{error}"))?;
    let mut downloaded = 0_u64;
    let mut last_fraction = 0.05_f64;
    while let Some(chunk) = response
        .chunk()
        .await
        .map_err(|error| format!("读取 App 更新失败：{error}"))?
    {
        file.write_all(&chunk)
            .map_err(|error| format!("保存 App 更新失败：{error}"))?;
        downloaded = downloaded.saturating_add(chunk.len() as u64);
        if let Some(total) = total.filter(|total| *total > 0) {
            let fraction = 0.05 + (downloaded as f64 / total as f64).min(1.0) * 0.70;
            if fraction - last_fraction >= 0.02 || downloaded >= total {
                let percent = (fraction * 100.0).round() as u8;
                emit_update_progress(
                    app,
                    format!("正在下载 App 更新… {percent}%"),
                    Some(fraction),
                    false,
                    None,
                );
                last_fraction = fraction;
            }
        }
    }
    file.flush()
        .map_err(|error| format!("保存 App 更新失败：{error}"))?;
    emit_update_progress(app, "正在校验 App 更新…", Some(0.8), false, None);
    // 双源 + sha256：无论来自主源还是备用源，都按同一 digest / 同源 `.sha256`
    // 旁注文件校验，保证落到本地的更新包完整、未被篡改。
    verify_update_asset_sha256(app, cfg, asset, destination, url).await?;
    emit_update_progress(app, "App 更新包校验通过。", Some(0.9), false, None);
    Ok(())
}


/// 校验已下载更新包的 sha256：优先用更新源直接提供的 digest；若资产未附带
/// digest（GitHub / Gitee 默认都不带），则按业界常见做法回退到与主包同路径的
/// `.sha256` 旁注文件（主源与备用源都尝试）。两者皆不可得时跳过校验（与旧行为一致）。
pub(crate) async fn verify_update_asset_sha256<R: Runtime>(
    app: &AppHandle<R>,
    cfg: &UpdateSourceConfig,
    asset: &GithubAsset,
    destination: &Path,
    url: &str,
) -> Result<(), String> {
    if let Some(expected) = asset.digest.as_deref() {
        return verify_sha256(destination, expected);
    }
    let mut sidecar_candidates: Vec<String> = vec![url.to_string()];
    if let Some(mirror) = cfg.mirror_asset_url(asset) {
        sidecar_candidates.push(mirror);
    }
    for candidate in sidecar_candidates.iter().filter(|candidate| !candidate.is_empty()) {
        if let Some(expected) = fetch_sha256_sidecar(cfg, candidate).await {
            return verify_sha256(destination, &expected);
        }
    }
    emit_update_progress(app, "未提供校验和，跳过完整性校验。", Some(0.85), false, None);
    Ok(())
}


/// 拉取 `<asset_url>.sha256` 旁注文件并解析其中的 hex 摘要。返回 None 表示
/// 不存在或格式不可识别（此时调用方跳校验，不报错）。
pub async fn fetch_sha256_sidecar(
    cfg: &UpdateSourceConfig,
    asset_url: &str,
) -> Option<String> {
    let sidecar = format!("{asset_url}.sha256");
    let user_agent = format!("Wall Harness Desk/{APP_VERSION}");
    let client = outbound_http_client(Duration::from_secs(20), &user_agent, true).ok()?;
    let request = attach_update_auth(
        client.get(&sidecar).header("Accept", "text/plain"),
        cfg,
    );
    let response = request.send().await.ok()?;
    if !response.status().is_success() {
        return None;
    }
    let text = response.text().await.ok()?;
    // 旁注文件通常为 `<hex>  <name>` 或纯 hex；取首个空白分隔的 token。
    let token = text.split_whitespace().next()?.to_string();
    if token.len() == 64 && token.chars().all(|character| character.is_ascii_hexdigit()) {
        Some(token)
    } else {
        None
    }
}


pub fn verify_sha256(path: &Path, expected: &str) -> Result<(), String> {
    // 流式摘要：安装包可能上百 MB，不能像插件 tarball 那样整包读进内存。
    let mut file = fs::File::open(path).map_err(|error| format!("读取更新包失败：{error}"))?;
    let mut hasher = Sha256::new();
    let mut buffer = [0_u8; 64 * 1024];
    loop {
        let read = file
            .read(&mut buffer)
            .map_err(|error| format!("读取更新包失败：{error}"))?;
        if read == 0 {
            break;
        }
        hasher.update(&buffer[..read]);
    }
    let digest = hasher.finalize();
    let actual = digest
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect::<String>();
    let expected = expected
        .split_once(':')
        .map(|(_, digest)| digest)
        .unwrap_or(expected);
    if actual.eq_ignore_ascii_case(expected) {
        Ok(())
    } else {
        Err("更新包完整性校验失败，请重试。".to_string())
    }
}


pub fn update_root() -> PathBuf {
    env::temp_dir().join(format!(
        "WallHarnessDesk-Update-{}-{}",
        std::process::id(),
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|duration| duration.as_nanos())
            .unwrap_or_default()
    ))
}


/// 云端主源专用下载器：与插件 tarball 下载器完全独立。
/// 流式写盘 + 进度事件 + 大小上限 + 服务端 sha256 强制校验，
/// 只有校验通过的文件才会交给安装段执行。
pub(crate) async fn download_cloud_app_package<R: Runtime>(
    app: &AppHandle<R>,
    cfg: &CloudConfig,
    pkg: &CloudAppPackage,
    destination: &Path,
) -> Result<(), String> {
    if !valid_cloud_download_path(&pkg.download_path) {
        return Err("云端下发的下载路径不合法。".to_string());
    }
    if pkg.sha256.trim().is_empty() {
        return Err("云端安装包缺少 sha256 校验值，已拒绝安装。".to_string());
    }
    let url = format!("{}{}", cfg.base_url.trim_end_matches('/'), pkg.download_path);
    emit_update_progress(app, "正在从管控端下载 App 更新…", Some(0.05), false, None);
    let client = reqwest::Client::builder()
        .timeout(Duration::from_secs(300))
        .no_proxy()
        .build()
        .map_err(|error| format!("创建 App 下载客户端失败：{error}"))?;
    let response = client
        .get(&url)
        .header("Authorization", format!("Bearer {}", cfg.token))
        .header("Accept", "application/octet-stream")
        .header("Accept-Encoding", "identity")
        // 服务端按该幂等键写下载记录：断点续传/重试不会产生重复计数。
        .header("X-Download-Id", new_message_id())
        .send()
        .await
        .map_err(|error| format!("下载 App 更新失败：{error}"))?;
    if !response.status().is_success() {
        return Err(format!("下载 App 更新失败（HTTP {}）", response.status()));
    }
    let total = response.content_length().unwrap_or(pkg.file_size);
    let mut response = response;
    let mut downloaded = 0_u64;
    let mut last_fraction = 0.05_f64;
    {
        let mut file = fs::File::create(destination)
            .map_err(|error| format!("创建 App 更新文件失败：{error}"))?;
        while let Some(chunk) = response
            .chunk()
            .await
            .map_err(|error| format!("读取 App 更新失败：{error}"))?
        {
            downloaded = downloaded.saturating_add(chunk.len() as u64);
            if downloaded > MAX_CLOUD_APP_PACKAGE_SIZE {
                drop(file);
                let _ = fs::remove_file(destination);
                return Err("云端安装包超过 512MB 上限。".to_string());
            }
            file.write_all(&chunk)
                .map_err(|error| format!("保存 App 更新失败：{error}"))?;
            if total > 0 {
                let fraction = 0.05 + (downloaded as f64 / total as f64).min(1.0) * 0.70;
                if fraction - last_fraction >= 0.02 || downloaded >= total {
                    let percent = (fraction * 100.0).round() as u8;
                    emit_update_progress(
                        app,
                        format!("正在从管控端下载 App 更新… {percent}%"),
                        Some(fraction),
                        false,
                        None,
                    );
                    last_fraction = fraction;
                }
            }
        }
        file.flush()
            .map_err(|error| format!("保存 App 更新失败：{error}"))?;
    }
    if pkg.file_size > 0 && downloaded != pkg.file_size {
        let _ = fs::remove_file(destination);
        return Err(format!(
            "下载不完整（{downloaded}/{} 字节），请重试。",
            pkg.file_size
        ));
    }
    emit_update_progress(app, "正在校验 App 更新…", Some(0.85), false, None);
    if let Err(error) = verify_sha256(destination, &pkg.sha256) {
        let _ = fs::remove_file(destination);
        return Err(error);
    }
    emit_update_progress(app, "App 更新包校验通过。", Some(0.9), false, None);
    Ok(())
}


#[cfg(target_os = "macos")]
pub(crate) fn launch_macos_replacement(
    app: &AppHandle,
    archive: &Path,
    expected_version: &str,
    update_root: &Path,
) -> Result<(), String> {
    let current_app = current_app_bundle().ok_or("当前 App 不是可自动替换的 macOS 应用包。")?;
    let extraction = update_root.join("extracted");
    fs::create_dir_all(&extraction).map_err(|error| format!("创建更新目录失败：{error}"))?;
    let output = hidden_command("/usr/bin/tar")
        .args(["-xzf"])
        .arg(archive)
        .args(["-C"])
        .arg(&extraction)
        .output()
        .map_err(|error| format!("解压 App 更新失败：{error}"))?;
    if !output.status.success() {
        return Err(format!(
            "解压 App 更新失败：{}",
            String::from_utf8_lossy(&output.stderr).trim()
        ));
    }
    let updated_app = find_app_bundle(&extraction).ok_or("更新包中没有找到 macOS App。")?;
    let updated_version = macos_app_version(&updated_app).ok_or("更新包中的 App 缺少版本信息。")?;
    if updated_version != expected_version {
        return Err("更新包版本与 Release 不一致。".to_string());
    }
    let signature = hidden_command("/usr/bin/codesign")
        .args(["--verify", "--deep", "--strict"])
        .arg(&updated_app)
        .output()
        .map_err(|error| format!("校验 App 签名失败：{error}"))?;
    if !signature.status.success() {
        return Err(format!(
            "更新包签名校验失败：{}",
            String::from_utf8_lossy(&signature.stderr).trim()
        ));
    }
    let script = update_root.join("replace-app.sh");
    let current_pid = std::process::id();
    let contents = format!(
        "#!/bin/sh\nset -eu\nold_pid={current_pid}\nwhile kill -0 \"$old_pid\" 2>/dev/null; do sleep 0.25; done\nrm -rf {current}\nmv {updated} {current}\nopen -n {current}\nrm -f \"$0\"\n",
        current = shell_quote(&current_app),
        updated = shell_quote(&updated_app),
    );
    fs::write(&script, contents).map_err(|error| format!("准备 App 替换程序失败：{error}"))?;
    let output = hidden_command("/bin/sh")
        .arg(&script)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|error| format!("启动 App 替换程序失败：{error}"))?;
    let _ = output.id();
    emit_update_progress(
        app,
        "更新完成，正在重启 Wall Harness Desk…",
        Some(1.0),
        true,
        None,
    );
    app.exit(0);
    Ok(())
}


/// 与更新源无关的安装段：接收「已下载且已校验」的本地文件和真实文件名，
/// 按平台拉起安装程序。云端源与 Gitee/GitHub Release 源共用这一段，
/// 避免为不同来源维护两套 Windows / macOS / Linux 安装逻辑。
#[allow(unused_variables)]
fn install_downloaded_app_update(
    app: &AppHandle,
    archive: &Path,
    version: &str,
    file_name: &str,
    fallback_url: &str,
    root: &Path,
) -> Result<(), String> {
    #[cfg(target_os = "macos")]
    {
        if file_name.to_ascii_lowercase().ends_with(".app.tar.gz") {
            launch_macos_replacement(app, archive, version, root)?;
        } else {
            if fallback_url.is_empty() {
                return Err("该安装包需要手动打开安装，请在下载目录中找到它。".to_string());
            }
            open_external_url(fallback_url)?;
            emit_update_progress(app, "已打开 macOS 安装包下载。", Some(1.0), true, None);
        }
    }
    #[cfg(target_os = "windows")]
    {
        if file_name.to_ascii_lowercase().ends_with(".msi") {
            hidden_command("msiexec.exe")
                .args(["/i"])
                .arg(archive)
                .spawn()
                .map_err(|error| format!("启动 Windows 安装程序失败：{error}"))?;
        } else {
            hidden_command(archive)
                .spawn()
                .map_err(|error| format!("启动 Windows 安装程序失败：{error}"))?;
        }
        emit_update_progress(
            app,
            "安装程序已启动，正在退出旧版本…",
            Some(1.0),
            true,
            None,
        );
        app.exit(0);
    }
    #[cfg(target_os = "linux")]
    {
        if file_name.to_ascii_lowercase().ends_with(".appimage") {
            let mut permissions = fs::metadata(archive)
                .map_err(|error| format!("读取 AppImage 权限失败：{error}"))?
                .permissions();
            use std::os::unix::fs::PermissionsExt;
            permissions.set_mode(permissions.mode() | 0o755);
            fs::set_permissions(archive, permissions)
                .map_err(|error| format!("设置 AppImage 权限失败：{error}"))?;
            hidden_command(archive)
                .spawn()
                .map_err(|error| format!("启动 AppImage 失败：{error}"))?;
            emit_update_progress(app, "新版本 AppImage 已启动。", Some(1.0), true, None);
        } else {
            if fallback_url.is_empty() {
                return Err("该安装包需要手动打开安装，请在下载目录中找到它。".to_string());
            }
            open_external_url(fallback_url)?;
            emit_update_progress(app, "已打开 Linux 安装包下载。", Some(1.0), true, None);
        }
    }
    Ok(())
}


pub(crate) async fn install_app_update_inner(
    app: &AppHandle,
    state: &HarnessState,
) -> Result<AppUpdateStatus, String> {
    if state.app_update_installing.swap(true, Ordering::AcqRel) {
        return Err("App 更新正在进行，请等待当前更新完成。".to_string());
    }
    let result: Result<AppUpdateStatus, String> = async {
        // 重新解析一次：安装时以最新元数据为准，避免用户看到 A 版本却装了 B 版本。
        let (status, plan) = resolve_app_update(app).await?;
        if !status.available {
            return Ok(status);
        }
        let root = update_root();
        fs::create_dir_all(&root).map_err(|error| format!("创建更新目录失败：{error}"))?;
        let (file_name, version, fallback_url) = match plan {
            AppUpdatePlan::Cloud(pkg) => {
                let name = safe_asset_filename(&pkg.file_name);
                let archive = root.join(&name);
                let cfg = load_cloud_config(app);
                download_cloud_app_package(app, &cfg, &pkg, &archive).await?;
                (name, pkg.version.clone(), String::new())
            }
            AppUpdatePlan::Release(release) => {
                let asset = platform_app_asset(&release)
                    .ok_or("最新 Release 没有当前系统的安装包。".to_string())?
                    .clone();
                let cfg = load_update_source_config(app)
                    .ok_or("未配置更新源，无法安装更新。".to_string())?;
                let name = safe_asset_filename(&asset.name);
                let archive = root.join(&name);
                download_update_asset(app, &cfg, &asset, &archive).await?;
                (
                    name,
                    release_version(&release),
                    asset.browser_download_url.clone(),
                )
            }
            AppUpdatePlan::None => return Ok(status),
        };
        let archive = root.join(&file_name);
        install_downloaded_app_update(app, &archive, &version, &file_name, &fallback_url, &root)?;
        Ok(status)
    }
    .await;
    state.app_update_installing.store(false, Ordering::Release);
    match &result {
        Err(error) => {
            emit_update_progress(app, "App 更新失败。", None, true, Some(error.clone()));
            notify_system(app, state, "App 更新失败", error);
        }
        Ok(_) => {
            notify_system(app, state, "App 已更新", "更新已安装，正在应用。");
        }
    }
    result
}


/// 兼容区间的中文说明，用于进度、状态与错误文案（口径只在这里拼一次）。
pub(crate) fn dsh_compat_description() -> String {
    format!(
        "dsh 兼容区间 {} 线（≥ {}）",
        DSH_COMPATIBLE_LINE, DSH_COMPATIBLE_MIN
    )
}


/// 向 npm 查询 dsh 已发布的全部版本号（含 latest / next 指向的版本）。
///
/// 请求精简元数据（`application/vnd.npm.install-v1+json`）：完整文档带着每个
/// 版本的文件清单，响应能大出两个数量级，这里只需要版本号。
pub(crate) async fn published_dsh_versions() -> Result<Vec<String>, String> {
    let user_agent = format!("Wall Harness Desk/{APP_VERSION}");
    let client = outbound_http_client(Duration::from_secs(20), &user_agent, false)
        .map_err(|error| format!("创建 dsh 更新检查客户端失败：{error}"))?;
    let response = client
        .get(NPM_METADATA_URL)
        .header("Accept", "application/vnd.npm.install-v1+json")
        .send()
        .await
        .map_err(|error| format!("检查 dsh 更新失败：{}", describe_request_error(&error)))?;
    if !response.status().is_success() {
        return Err(format!("npm 返回 HTTP {}", response.status()));
    }
    let metadata = response
        .json::<NpmMetadata>()
        .await
        .map_err(|error| format!("解析 dsh 更新信息失败：{error}"))?;
    let mut versions = metadata
        .versions
        .into_iter()
        .map(|(version, _)| version)
        .filter(|version| is_safe_package_version(version))
        .collect::<Vec<_>>();
    // dist-tags 里的版本理论上也在 versions 里，但两个来源都取一遍更稳：
    // npm 的精简文档在极端情况下可能省掉未打 tag 的版本。
    for tagged in [metadata.dist_tags.latest, metadata.dist_tags.next]
        .into_iter()
        .flatten()
    {
        if !tagged.is_empty() && !versions.iter().any(|version| version == &tagged) {
            versions.push(tagged);
        }
    }
    if versions.is_empty() {
        return Err("npm 未返回 dsh 的可用版本。".to_string());
    }
    Ok(versions)
}


/// 「安装内置 dsh」的版本决策结果。
#[derive(Clone, Debug)]
pub(crate) struct BundledDshTarget {
    /// 最终要安装的版本。
    pub(crate) version: String,
    /// 版本是否来自 npm 清单；false 表示 npm 查不到、用了随包兜底常量。
    pub(crate) from_npm: bool,
    /// npm 上存在、但超出兼容区间而被跳过的更新版本（用于告知用户）。
    pub(crate) skipped_incompatible: Option<String>,
}


/// 决定「安装内置 dsh」装哪个版本：只从兼容区间里挑最新的，查不到才退回
/// 随包常量 DSH_VERSION。
///
/// 不能直接取 npm 的 latest/next：那是上游的发布节奏，不代表客户端能驱动。
/// 宁可装区间内的旧版本，也不要装一个客户端跑不起来的 dsh。
pub(crate) async fn resolve_bundled_dsh_target() -> BundledDshTarget {
    let Ok(versions) = published_dsh_versions().await else {
        return BundledDshTarget {
            version: DSH_VERSION.to_string(),
            from_npm: false,
            skipped_incompatible: None,
        };
    };
    let newest_any = newest_version(versions.iter().map(String::as_str));
    match newest_compatible_dsh_version(versions.iter().map(String::as_str)) {
        Some(version) => {
            let skipped_incompatible = newest_any
                .filter(|newest| newest != &version && is_newer_version(newest, &version));
            BundledDshTarget {
                version,
                from_npm: true,
                skipped_incompatible,
            }
        }
        // 区间内一个版本都没有：用兜底常量（它本身必须兼容，见单测），
        // 同时把「npm 上更高但不兼容」的版本告诉调用方。
        None => BundledDshTarget {
            version: DSH_VERSION.to_string(),
            from_npm: false,
            skipped_incompatible: newest_any,
        },
    }
}


pub(crate) async fn check_dsh_update_inner(app: &AppHandle) -> Result<DshUpdateStatus, String> {
    // 「当前生效」永远是探测出来的那一份（可能是系统 dsh / DSH_BIN），
    // 「内置已装」才是 managed_dsh_version。两者混用会让「选了系统 dsh 却显示内置版本」。
    let command = dsh_command(app);
    let active_source = Some(dsh_source(app, command.as_ref()));
    let active_version = command
        .as_ref()
        .and_then(|command| dsh_probe_version(&command.program));
    let current_version = managed_dsh_version(Some(app));
    if current_version.is_none() {
        // 还没装内置 dsh：状态列只留一句话，点安装前想知道的关键信息
        // （会装哪个版本）一并带上；兼容区间的详细说明交给按钮下方的
        // `#dsh-compat-note`，别把状态列撑成长段落。
        let target = resolve_bundled_dsh_target().await;
        let status = format!("尚未安装内置 dsh，点上方按钮安装（将装 {}）。", target.version);
        return Ok(DshUpdateStatus {
            managed: false,
            current_version: None,
            active_version,
            active_source,
            latest_version: Some(target.version),
            available: false,
            status,
        });
    }
    let versions = published_dsh_versions().await?;
    // 只和「兼容」的最新版比：npm 上 0.3.x 之类不该被当成「该升级了」。
    let latest = newest_compatible_dsh_version(versions.iter().map(String::as_str))
        .ok_or_else(|| format!("npm 上 dsh 没有与当前客户端兼容的版本（{}）。", dsh_compat_description()))?;
    let newest_any = newest_version(versions.iter().map(String::as_str));
    let incompatible_note = newest_any
        .as_deref()
        .filter(|newest| is_newer_version(newest, &latest))
        .map(|newest| format!("；npm 上还有 {newest}，超出兼容区间，不会自动安装"))
        .unwrap_or_default();
    let current = current_version.unwrap_or_default();
    let available = is_newer_version(&latest, &current);
    Ok(DshUpdateStatus {
        managed: true,
        current_version: Some(current.clone()),
        active_version,
        active_source,
        latest_version: Some(latest.clone()),
        available,
        status: if available {
            format!("发现内置 dsh 新版本 {latest}{incompatible_note}")
        } else {
            format!("内置 dsh 已是最新版本 {current}{incompatible_note}")
        },
    })
}


pub(crate) async fn install_dsh_update_inner(
    app: &AppHandle,
    state: &HarnessState,
    version: String,
) -> Result<RuntimeStatus, String> {
    install_dsh_version_inner(app, state, version, false, false).await
}


/// 安装指定版本的内置 dsh。
///
/// `activate = true` 时安装完成后立刻把偏好锁到该版本（用户在版本列表里点「使用」）；
/// `false` 时只落盘，是否生效取决于用户有没有锁定别的版本 —— 未锁定时「最高版本胜出」，
/// 锁定在旧版本时新版本只待着，等用户主动切换。
pub(crate) async fn install_dsh_version_inner(
    app: &AppHandle,
    state: &HarnessState,
    version: String,
    activate: bool,
    allow_incompatible: bool,
) -> Result<RuntimeStatus, String> {
    if !is_safe_package_version(&version) {
        return Err("dsh 版本号无效。".to_string());
    }
    // 自动更新 / 旧界面默认拦截区间外版本；但用户在「高级」里手动选择、且界面已给出
    // 「可能不兼容」警告时（allow_incompatible=true）不阻止安装，风险由用户自行承担。
    if !is_compatible_dsh_version(&version) && !allow_incompatible {
        return Err(format!(
            "dsh {version} 不在{}内，已取消安装。",
            dsh_compat_description()
        ));
    }
    if state.runtime_installing.swap(true, Ordering::AcqRel) {
        return Err("运行时更新正在进行，请等待当前更新完成。".to_string());
    }
    let was_running = snapshot(state).running;
    let result = async {
        let node_root =
            managed_node_root(Some(app)).ok_or("未找到内置 Node.js，请先安装运行时。")?;
        let runtime_root = preferred_runtime_root(app);
        let staging = runtime_root.join(format!(".dsh-update-{}-{}", std::process::id(), version));
        let dsh_root = runtime_root.join("dsh").join(&version);
        fs::create_dir_all(&staging).map_err(|error| format!("创建 dsh 更新目录失败：{error}"))?;
        let dsh_staging = staging.join("dsh");
        fs::create_dir_all(&dsh_staging)
            .map_err(|error| format!("创建 dsh 临时目录失败：{error}"))?;
        // 先下载并安装到临时目录，期间 Harness 保持运行、用户可继续使用。
        // 下载/安装全部完成、确认新版本可用之后，才短暂停止 Harness 来替换
        // 版本目录，替换完成后由调用方重新启动，把打断用户的时间压到最短。
        emit_runtime_progress(
            app,
            state,
            format!("正在下载并安装内置 dsh {version}…（Harness 可继续使用）"),
            Some(0.08),
            false,
            None,
        );
        install_dsh_package(app, state, &node_root, &dsh_staging, &version, None)?;
        emit_runtime_progress(
            app,
            state,
            "下载完成，正在校验内置 dsh…",
            Some(0.82),
            false,
            None,
        );
        if !is_executable(&dsh_executable(&dsh_staging)) {
            return Err("npm 安装完成，但没有生成 dsh 命令。".to_string());
        }
        // 下载与校验已完成，此时才停止 Harness，随即替换版本目录。
        // 标记受控停止，避免自愈守护在替换窗口内误拉起旧版本。
        if was_running {
            state.stop_requested.store(true, Ordering::Release);
            stop_harness_inner(app, state);
        }
        fs::create_dir_all(runtime_root.join("dsh"))
            .map_err(|error| format!("创建 dsh 版本目录失败：{error}"))?;
        if dsh_root.exists() {
            fs::remove_dir_all(&dsh_root).map_err(|error| format!("替换 dsh 版本失败：{error}"))?;
        }
        fs::rename(&dsh_staging, &dsh_root)
            .map_err(|error| format!("保存 dsh 更新失败：{error}"))?;
        let _ = fs::remove_dir_all(&staging);
        emit_runtime_progress(app, state, "内置 dsh 更新完成。", Some(1.0), true, None);
        Ok(())
    }
    .await;
    state.runtime_installing.store(false, Ordering::Release);
    if let Err(error) = &result {
        // 下载阶段失败时 Harness 仍在运行，start_harness_inner 检测到已运行
        // 会直接返回，不会重复启动；替换阶段失败时则在这里重新拉起 Harness。
        if was_running {
            state.stop_requested.store(false, Ordering::Release);
            let _ = start_harness_inner(app, state).await;
        }
        emit_runtime_progress(
            app,
            state,
            "内置 dsh 更新失败。",
            None,
            true,
            Some(error.clone()),
        );
        notify_system(app, state, "内置 dsh 更新失败", error);
    } else {
        notify_system(app, state, "内置 dsh 已更新", &format!("已更新到 {version}"));
    }
    result?;
    // 用户明确点了「使用这个版本」：装完就把偏好锁到它，下一次启动即生效。
    if activate {
        let mut pref = load_runtime_preference(app);
        pref.dsh_version = Some(version.clone());
        if let Err(error) = save_runtime_preference(app, &pref) {
            crate::report_queue::client_log(app, "warn", &format!("写入 dsh 版本偏好失败：{error}"));
        }
    }
    // 内置 dsh 不写用户 PATH，只清掉老版本遗留的包装脚本。
    unlink_dsh_from_path(app);
    if was_running {
        state.stop_requested.store(false, Ordering::Release);
        start_harness_inner(app, state).await?;
    }
    Ok(runtime_status_snapshot(app, state))
}


pub(crate) fn disabled_app_update_status() -> AppUpdateStatus {
    AppUpdateStatus {
        configured: false,
        current_version: APP_VERSION.to_string(),
        latest_version: None,
        available: false,
        status: "未配置更新源，已跳过更新检查。".to_string(),
        source: "none".to_string(),
        release_url: None,
        download_url: None,
        asset_name: None,
        notes: None,
    }
}


fn update_source_view(cfg: &UpdateSourceConfig) -> UpdateSourceView {
    UpdateSourceView {
        provider: if cfg.is_gitee() { "gitee".to_string() } else { "github".to_string() },
        owner: cfg.owner.clone(),
        repo: cfg.repo.clone(),
        has_token: !cfg.access_token.is_empty(),
        mirror: cfg.mirror.clone(),
    }
}


#[tauri::command]
pub(crate) fn get_update_source_config(app: AppHandle) -> Option<UpdateSourceView> {
    load_update_source_config(&app).as_ref().map(update_source_view)
}


/// 切换更新源类型（gitee / github）：仅改写 update.json 的 `provider` 字段，
/// 其余字段（owner/repo/access_token/mirror）原样保留；下次检查更新即生效。
#[tauri::command]
pub(crate) fn save_update_source_provider(
    app: AppHandle,
    provider: String,
) -> Result<UpdateSourceView, String> {
    let normalized = provider.trim().to_ascii_lowercase();
    if normalized != "gitee" && normalized != "github" {
        return Err(format!("不支持的更新源类型：{provider}"));
    }
    let path = app
        .path()
        .app_data_dir()
        .map_err(|error| format!("定位更新源配置目录失败：{error}"))?
        .join(UPDATE_SOURCE_CONFIG_FILE);
    let contents = fs::read_to_string(&path)
        .map_err(|_| "尚未配置更新源（update.json 不存在），无法切换类型。".to_string())?;
    let mut cfg: UpdateSourceConfig = serde_json::from_str(contents.trim())
        .map_err(|error| format!("解析 update.json 失败：{error}"))?;
    cfg.provider = normalized;
    let json = serde_json::to_string_pretty(&cfg)
        .map_err(|error| format!("序列化 update.json 失败：{error}"))?;
    fs::write(&path, format!("{json}\n"))
        .map_err(|error| format!("写入 update.json 失败：{error}"))?;
    Ok(update_source_view(&cfg))
}


/// 校验备用源（mirror）格式：空字符串表示关闭备用源（单源模式）；非空时
/// 必须是 https 根域名（不含路径/查询串/锚点），例如 `https://mirror.example.com`。
/// 下载时只取 `scheme://host` 部分拼接到主 URL 路径，附带路径会被当成目录层级
/// 导致 404，故在此严格限制为裸 origin。
fn validate_mirror(mirror: &str) -> Result<(), String> {
    let mirror = mirror.trim();
    if mirror.is_empty() {
        return Ok(());
    }
    if !mirror.to_ascii_lowercase().starts_with("https://") {
        return Err("备用源必须是 https 地址。".to_string());
    }
    let host_part = &mirror["https://".len()..];
    if host_part.is_empty() || host_part.contains(['/', '?', '#']) {
        return Err(
            "备用源须为 https 根域名（不含路径或查询串），例如 https://mirror.example.com。"
                .to_string(),
        );
    }
    Ok(())
}


/// 设置备用下载源（mirror）：仅改写 update.json 的 `mirror` 字段，其余字段
/// 原样保留；下次检查/安装更新时即按「主源 + 备用源」双源顺序下载，提升弱网
/// 或单源故障时的更新韧性。空字符串表示关闭备用源（仅用主源）。
#[tauri::command]
pub(crate) fn save_update_source_mirror(
    app: AppHandle,
    mirror: String,
) -> Result<UpdateSourceView, String> {
    validate_mirror(&mirror)?;
    let path = app
        .path()
        .app_data_dir()
        .map_err(|error| format!("定位更新源配置目录失败：{error}"))?
        .join(UPDATE_SOURCE_CONFIG_FILE);
    let contents = fs::read_to_string(&path)
        .map_err(|_| "尚未配置更新源（update.json 不存在），无法设置备用源。".to_string())?;
    let mut cfg: UpdateSourceConfig = serde_json::from_str(contents.trim())
        .map_err(|error| format!("解析 update.json 失败：{error}"))?;
    cfg.mirror = mirror.trim().to_string();
    let json = serde_json::to_string_pretty(&cfg)
        .map_err(|error| format!("序列化 update.json 失败：{error}"))?;
    fs::write(&path, format!("{json}\n"))
        .map_err(|error| format!("写入 update.json 失败：{error}"))?;
    Ok(update_source_view(&cfg))
}


#[tauri::command]
pub(crate) async fn check_app_update(
    app: AppHandle,
    state: State<'_, HarnessState>,
) -> Result<AppUpdateStatus, String> {
    let (status, _) = resolve_app_update(&app).await?;
    // 云端发布新版本后，自动检查也要给一次系统级提醒；同一版本进程内只提醒一次。
    if status.available {
        if let Some(version) = status.latest_version.as_ref() {
            let already_notified = {
                let mut last = state
                    .last_update_notice
                    .lock()
                    .unwrap_or_else(|poisoned| poisoned.into_inner());
                if last.as_str() == version.as_str() {
                    true
                } else {
                    *last = version.clone();
                    false
                }
            };
            if !already_notified {
                notify_system(
                    &app,
                    &*state,
                    "发现新版本",
                    &format!("Wall Harness Desk {version} 已发布，可在设置中更新。"),
                );
            }
        }
    }
    Ok(status)
}


#[tauri::command]
pub(crate) async fn install_app_update(
    app: AppHandle,
    state: State<'_, HarnessState>,
) -> Result<AppUpdateStatus, String> {
    install_app_update_inner(&app, &*state).await
}


#[tauri::command]
pub(crate) async fn check_dsh_update(app: AppHandle) -> Result<DshUpdateStatus, String> {
    check_dsh_update_inner(&app).await
}


#[tauri::command]
pub(crate) async fn install_dsh_update(
    app: AppHandle,
    state: State<'_, HarnessState>,
    version: String,
) -> Result<RuntimeStatus, String> {
    install_dsh_update_inner(&app, &state, version).await
}


/// 安装并立即启用某个内置 dsh 版本（版本列表里的「安装/使用」）。
#[tauri::command]
pub(crate) async fn install_dsh_version(
    app: AppHandle,
    state: State<'_, HarnessState>,
    version: String,
    allow_incompatible: Option<bool>,
) -> Result<RuntimeStatus, String> {
    install_dsh_version_inner(
        &app,
        &state,
        version,
        true,
        allow_incompatible.unwrap_or(false),
    )
    .await
}


#[tauri::command]
pub fn open_release_page(url: String) -> Result<(), String> {
    open_external_url(&url)
}


#[tauri::command]
pub fn open_releases_page(app: AppHandle) -> Result<(), String> {
    let cfg = load_update_source_config(&app)
        .ok_or_else(|| "未配置更新源，没有可打开的下载页。".to_string())?;
    open_external_url(&cfg.releases_page_url())
}


pub(crate) fn logs_directory(app: &AppHandle) -> PathBuf {
    app.path()
        .app_data_dir()
        .map(|path| path.join("logs"))
        .unwrap_or_else(|_| preferred_runtime_root(app).join("../logs"))
}


#[tauri::command]
pub fn open_runtime_directory(app: AppHandle) -> Result<(), String> {
    open_directory(&preferred_runtime_root(&app))
}


#[tauri::command]
pub fn open_logs_directory(app: AppHandle) -> Result<(), String> {
    open_directory(&logs_directory(&app))
}


#[cfg(test)]
mod tests {
    use super::validate_mirror;
    use super::{
        cloud_package_status, current_platform, valid_cloud_download_path, verify_sha256,
        CloudAppPackage, CLOUD_APP_PACKAGE_DOWNLOAD_PREFIX,
    };
    use sha2::{Digest, Sha256};
    use std::{env, fs};

    fn cloud_pkg(version: &str) -> CloudAppPackage {
        CloudAppPackage {
            version: version.to_string(),
            os: "windows".to_string(),
            arch: "x86_64".to_string(),
            file_name: "WallHarnessDesk-0.0.7-setup.exe".to_string(),
            file_size: 1024,
            sha256: "a".repeat(64),
            download_path: format!("{CLOUD_APP_PACKAGE_DOWNLOAD_PREFIX}1"),
            notes: Some("云端发布".to_string()),
            mandatory: false,
        }
    }

    #[test]
    fn cloud_download_path_only_accepts_relative_endpoint() {
        assert!(valid_cloud_download_path("/api/v1/client/app-package/download/12"));
        assert!(!valid_cloud_download_path("https://evil.example.com/setup.exe"));
        assert!(!valid_cloud_download_path("/api/v1/client/app-package/download/12?token=x"));
        assert!(!valid_cloud_download_path("/api/v1/plugin/x/download"));
        assert!(!valid_cloud_download_path("/api/v1/client/app-package/download/\\..\\etc"));
    }

    #[test]
    fn cloud_status_requires_newer_version_and_checksum() {
        let mut pkg = cloud_pkg("999.0.0");
        let status = cloud_package_status(&pkg);
        assert!(status.available);
        assert_eq!(status.source, "cloud");
        assert_eq!(status.latest_version.as_deref(), Some("999.0.0"));
        assert_eq!(status.asset_name.as_deref(), Some("WallHarnessDesk-0.0.7-setup.exe"));

        pkg.sha256.clear();
        assert!(!cloud_package_status(&pkg).available);

        let mut pkg = cloud_pkg("999.0.0");
        pkg.download_path = "https://evil.example.com/setup.exe".to_string();
        assert!(!cloud_package_status(&pkg).available);

        // 旧版本不会被当成可更新，避免降级安装。
        assert!(!cloud_package_status(&cloud_pkg("0.0.1")).available);

        // 错配平台的包即使摘要齐全也不能安装。
        let mut wrong_platform = cloud_pkg("999.0.0");
        wrong_platform.os = "plan9".to_string();
        assert!(!cloud_package_status(&wrong_platform).available);

        let mut forced = cloud_pkg("999.0.0");
        forced.mandatory = true;
        assert!(cloud_package_status(&forced).status.contains("强制更新"));
    }

    #[test]
    fn platform_values_match_server_contract() {
        let (os, arch) = current_platform();
        assert!(matches!(os, "windows" | "macos" | "linux"));
        assert!(!arch.is_empty());
    }

    #[test]
    fn verify_sha256_streams_and_rejects_mismatch() {
        let bytes = b"wall harness desk installer payload";
        let expected = Sha256::digest(bytes)
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect::<String>();
        let path = env::temp_dir().join(format!("whd-sha256-{}.bin", std::process::id()));
        fs::write(&path, bytes).expect("write temp file");
        assert!(verify_sha256(&path, &expected).is_ok());
        assert!(verify_sha256(&path, &format!("sha256:{}", expected)).is_ok());
        assert!(verify_sha256(&path, &"0".repeat(64)).is_err());
        let _ = fs::remove_file(&path);
    }

    #[test]
    fn mirror_empty_disables_fallback() {
        assert!(validate_mirror("").is_ok());
        assert!(validate_mirror("   ").is_ok());
        assert!(validate_mirror("\t\n").is_ok());
    }

    #[test]
    fn mirror_valid_https_root_domain() {
        assert!(validate_mirror("https://mirror.example.com").is_ok());
        assert!(validate_mirror("  https://mirror.example.com  ").is_ok());
        assert!(validate_mirror("https://m.example.com").is_ok());
    }

    #[test]
    fn mirror_rejects_http() {
        assert!(validate_mirror("http://mirror.example.com").is_err());
    }

    #[test]
    fn mirror_rejects_path_or_query() {
        assert!(validate_mirror("https://mirror.example.com/").is_err());
        assert!(validate_mirror("https://mirror.example.com/path").is_err());
        assert!(validate_mirror("https://mirror.example.com?x=1").is_err());
        assert!(validate_mirror("https://mirror.example.com#frag").is_err());
    }

    #[test]
    fn mirror_rejects_missing_host() {
        assert!(validate_mirror("https://").is_err());
    }
}


