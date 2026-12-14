//! npm 搜索与安装包下载（仓库列表与优先级由用户配置）。
//!
//! 插件中心原来只有「管控端目录」一个来源：管控端没上架、或者干脆连不上，
//! 用户就装不了 npm 上已经有的插件。这里补一条直连 npm 的通路：
//! 搜索走 `/-/v1/search`，安装规格用 `name@version` 交给 `dsh plugin add`（底层 pnpm），
//! 安装包（tarball）单独下载一份，供「按本地插件上报管控端」使用。
//!
//! 仓库顺序是**用户配置**（`npm.json`，设置 → 高级 → npm 仓库），默认口径为
//! 「先 npmmirror，搜不到再走 npm 官方」。搜索与 tarball 解析共用同一份有序列表，
//! 避免出现「镜像搜到的包、安装包却去官网拉」这种前后不一致。
//!
//! 出网统一走 `outbound_http_client`：跟随客户端代理配置，与其它请求保持同一份
//! 代理/证书行为，不在这里另开一套网络栈。

#![allow(unused_imports)] // 兄弟模块 glob 导入属有意设计，未用到的不产生告警
use crate::prelude::*;

use crate::config::*;
use crate::models::*;
use crate::net::*;
use crate::version::*;
use crate::dsh::*;
use crate::runtime::*;
use crate::update::*;
use crate::util::*;
use crate::window::*;
use crate::platform::*;
use crate::tray::*;

/// npm 仓库配置文件名（App 数据目录下）。
const NPM_REGISTRY_CONFIG_FILE: &str = "npm.json";
const NPM_PAGE_SIZE: u32 = 20;
/// 插件 tarball 上限：dsh 插件都是纯 JS 包，几十 MB 已经属于异常，超了直接拒绝落盘。
const MAX_TARBALL_BYTES: u64 = 64 * 1024 * 1024;

/// 一条 npm 搜索结果（只保留列表卡片需要的字段，不把 registry 的原始大对象透给前端）。
#[derive(Serialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
pub(crate) struct NpmPackageHit {
    pub(crate) name: String,
    pub(crate) version: String,
    pub(crate) description: String,
    pub(crate) author: String,
    pub(crate) date: String,
    pub(crate) keywords: Vec<String>,
    pub(crate) npm_url: String,
    pub(crate) homepage: String,
    pub(crate) repository: String,
    /// 命中的仓库：`npmmirror` / `npmjs` 这类展示用短名。
    pub(crate) source: String,
    /// 命中的仓库根地址：安装时要用它注入 `npm_config_registry`，保证从同一个源取包。
    pub(crate) registry_url: String,
}

/// npm 包名白名单：只允许 registry 合法字符，拒绝 `..`、`/` 注入与控制字符。
/// 这里不追求覆盖 registry 的全部规则，只保证拼进 URL 时不可能越权访问别的路径。
pub fn is_safe_npm_name(name: &str) -> bool {
    let name = name.trim();
    if name.is_empty() || name.len() > 214 || name.contains("..") {
        return false;
    }
    let body = name.strip_prefix('@').unwrap_or(name);
    if body.is_empty() {
        return false;
    }
    body.chars()
        .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.' | '~' | '/'))
        && body.matches('/').count() <= 1
}

/// `@scope/pkg` → `@scope%2fpkg`（registry 元数据端点的路径编码）。
fn encode_package_path(name: &str) -> String {
    name.replace('/', "%2f")
}

fn npm_client(timeout: Duration) -> Result<reqwest::Client, String> {
    let user_agent = format!("Wall Harness Desk/{APP_VERSION}");
    outbound_http_client(timeout, &user_agent, false)
        .map_err(|error| format!("创建 npm 请求客户端失败：{error}"))
}

// ===== npm 仓库配置（npm.json）=====

fn registry_config_path(app: &AppHandle) -> Option<PathBuf> {
    app.path()
        .app_data_dir()
        .ok()
        .map(|dir| dir.join(NPM_REGISTRY_CONFIG_FILE))
}

/// registry 地址只接受 scheme + host（可带端口），拒绝路径 / 查询 / 片段。
///
/// 拼接用法是 `{base}/-/v1/search` 与 `{base}/{pkg}/{version}`，一旦允许带路径，
/// 很容易拼出 `/https://…` 这种越界地址；这里统一规范化成「只有根地址」。
pub(crate) fn normalize_registry_url(url: &str) -> Result<String, String> {
    let trimmed = url.trim().trim_end_matches('/');
    if trimmed.is_empty() {
        return Err("仓库地址不能为空，例如 https://registry.npmmirror.com".to_string());
    }
    let lower = trimmed.to_ascii_lowercase();
    if !lower.starts_with("https://") {
        return Err(format!(
            "仓库地址必须以 https:// 开头（npm 仓库要求 TLS）：{trimmed}"
        ));
    }
    let rest = trimmed
        .split_once("://")
        .map(|(_, rest)| rest)
        .unwrap_or_default();
    if rest.is_empty() {
        return Err(format!("仓库地址缺少主机名：{trimmed}"));
    }
    if rest.contains('/') || rest.contains('?') || rest.contains('#') {
        return Err(format!(
            "仓库地址只填根地址，不要带路径或参数：{trimmed}（正确写法如 https://registry.npmmirror.com）"
        ));
    }
    if rest.chars().any(|c| c.is_whitespace()) {
        return Err(format!("仓库地址不能包含空格：{trimmed}"));
    }
    Ok(format!("https://{rest}"))
}

/// 规整配置：去空白、地址规范化、丢弃无效项与重复地址，保持原有顺序。
///
/// 只要读盘就可能拿到手改坏的文件，因此「读」和「存」都过一遍这里，保证
/// 后续使用方拿到的永远是干净列表。
fn sanitize_registry_config(config: &NpmRegistryConfig) -> NpmRegistryConfig {
    let mut out: Vec<NpmRegistry> = Vec::new();
    for item in &config.registries {
        let Ok(url) = normalize_registry_url(&item.url) else {
            continue;
        };
        if out.iter().any(|existing| existing.url.eq_ignore_ascii_case(&url)) {
            continue;
        }
        let id = {
            let raw = item.id.trim();
            if raw.is_empty() {
                slug_from_url(&url)
            } else {
                raw.to_string()
            }
        };
        // id 也要去重：(自定义项复制粘贴时很容易撞 id)
        if out.iter().any(|existing| existing.id == id) {
            continue;
        }
        let name = {
            let raw = item.name.trim();
            if raw.is_empty() {
                slug_from_url(&url)
            } else {
                raw.to_string()
            }
        };
        out.push(NpmRegistry {
            id,
            name,
            url,
            enabled: item.enabled,
            builtin: item.builtin,
        });
    }
    NpmRegistryConfig { registries: out }
}

/// `https://registry.npmmirror.com` → `registry.npmmirror.com`（缺省展示名 / id）。
fn slug_from_url(url: &str) -> String {
    url.split_once("://")
        .map(|(_, rest)| rest)
        .unwrap_or(url)
        .replace(':', "-")
}

/// 读取仓库配置；文件缺失 / 损坏 / 全被清空时回落默认（npmmirror → npm 官方），
/// 用户永远不会因为配置坏掉而「搜不了包」。
pub(crate) fn load_registry_config(app: &AppHandle) -> NpmRegistryConfig {
    let config = registry_config_path(app)
        .and_then(|path| fs::read_to_string(path).ok())
        .and_then(|text| serde_json::from_str::<NpmRegistryConfig>(text.trim()).ok())
        .map(|config| sanitize_registry_config(&config))
        .filter(|config| !config.registries.is_empty());
    config.unwrap_or_default()
}

fn save_registry_config(
    app: &AppHandle,
    config: &NpmRegistryConfig,
) -> Result<NpmRegistryConfig, String> {
    // 先逐条校验再保存：用户填错地址 / 重复添加时要收到明确报错，
    // 而不是「保存成功但列表没变化」。
    let mut seen: Vec<String> = Vec::new();
    for item in &config.registries {
        let url = normalize_registry_url(&item.url)?;
        if seen.iter().any(|existing| existing.eq_ignore_ascii_case(&url)) {
            return Err(format!("npm 仓库已存在，无需重复添加：{url}"));
        }
        seen.push(url);
    }
    let config = sanitize_registry_config(config);
    if config.registries.is_empty() {
        return Err("至少要保留一个有效的 npm 仓库（https 根地址）。".to_string());
    }
    if !config.registries.iter().any(|item| item.enabled) {
        return Err("请至少启用一个 npm 仓库，否则搜索无法进行。".to_string());
    }
    let path =
        registry_config_path(app).ok_or_else(|| "定位 npm 仓库配置目录失败。".to_string())?;
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).map_err(|error| format!("创建配置目录失败：{error}"))?;
    }
    let json = serde_json::to_string_pretty(&config)
        .map_err(|error| format!("序列化 npm 仓库配置失败：{error}"))?;
    fs::write(&path, format!("{json}\n"))
        .map_err(|error| format!("写入 npm 仓库配置失败：{error}"))?;
    Ok(config)
}

/// 参与搜索的仓库：保持用户配置的顺序，跳过被禁用的项。
pub(crate) fn enabled_registries(app: &AppHandle) -> Result<Vec<NpmRegistry>, String> {
    let config = load_registry_config(app);
    let list: Vec<NpmRegistry> = config
        .registries
        .into_iter()
        .filter(|item| item.enabled)
        .collect();
    if list.is_empty() {
        return Err("没有启用的 npm 仓库，请到 设置 → 高级 → npm 仓库 勾选至少一个。".to_string());
    }
    Ok(list)
}

#[tauri::command]
pub(crate) fn get_npm_registry_config(app: AppHandle) -> NpmRegistryConfig {
    load_registry_config(&app)
}

/// 保存仓库配置（顺序即优先级）。写入前做完整校验，失败时原配置不动。
#[tauri::command]
pub(crate) fn set_npm_registry_config(
    app: AppHandle,
    config: NpmRegistryConfig,
) -> Result<NpmRegistryConfig, String> {
    save_registry_config(&app, &config)
}

/// 恢复默认仓库列表（npmmirror 优先，npm 官方兜底）。
#[tauri::command]
pub(crate) fn reset_npm_registry_config(
    app: AppHandle,
) -> Result<NpmRegistryConfig, String> {
    save_registry_config(&app, &NpmRegistryConfig::default())
}

/// 解析 `/-/v1/search` 的响应体。
///
/// npmmirror 与官方仓库的 search 响应结构一致（npmmirror 是 cnpmcore 实现），
/// 差别只在镜像没有 `links` 字段 —— 因此 `npm_url` 缺失时回落到 npmjs.com 的包页。
fn parse_search_payload(
    payload: &serde_json::Value,
    source: &str,
    registry_url: &str,
) -> Vec<NpmPackageHit> {
    let objects = payload
        .get("objects")
        .and_then(|value| value.as_array())
        .cloned()
        .unwrap_or_default();
    let mut hits = Vec::new();
    for object in objects {
        let Some(package) = object.get("package") else {
            continue;
        };
        let name = package
            .get("name")
            .and_then(|value| value.as_str())
            .unwrap_or("")
            .to_string();
        if name.is_empty() {
            continue;
        }
        let field = |key: &str| {
            package
                .get(key)
                .and_then(|value| value.as_str())
                .unwrap_or("")
                .to_string()
        };
        let links = package.get("links");
        let link = |key: &str| {
            links
                .and_then(|value| value.get(key))
                .and_then(|value| value.as_str())
                .unwrap_or("")
                .to_string()
        };
        // 官方仓库给 publisher，镜像给 publisher 或 maintainers；两处都取不到就留空。
        let author = package
            .get("publisher")
            .and_then(|value| value.get("username"))
            .and_then(|value| value.as_str())
            .or_else(|| {
                package
                    .get("maintainers")
                    .and_then(|value| value.as_array())
                    .and_then(|items| items.first())
                    .and_then(|item| item.get("username"))
                    .and_then(|value| value.as_str())
            })
            .unwrap_or("")
            .to_string();
        let keywords = package
            .get("keywords")
            .and_then(|value| value.as_array())
            .map(|items| {
                items
                    .iter()
                    .filter_map(|item| item.as_str().map(str::to_string))
                    .take(6)
                    .collect::<Vec<_>>()
            })
            .unwrap_or_default();
        hits.push(NpmPackageHit {
            name: name.clone(),
            version: field("version"),
            description: field("description"),
            author,
            date: field("date"),
            keywords,
            npm_url: {
                let url = link("npm");
                if url.is_empty() {
                    format!("https://www.npmjs.com/package/{name}")
                } else {
                    url
                }
            },
            homepage: link("homepage"),
            repository: link("repository"),
            source: source.to_string(),
            registry_url: registry_url.to_string(),
        });
    }
    hits
}

/// 在指定 registry 上搜索。
async fn search_one_registry(
    client: &reqwest::Client,
    base: &str,
    source: &str,
    text: &str,
    size: u32,
) -> Result<Vec<NpmPackageHit>, String> {
    let size_text = size.to_string();
    let response = client
        .get(format!("{base}/-/v1/search"))
        .header("Accept", "application/json")
        .query(&[("text", text), ("size", size_text.as_str()), ("from", "0")])
        .send()
        .await
        .map_err(|error| {
            format!("{source} 搜索请求失败：{}", describe_request_error(&error))
        })?;
    if !response.status().is_success() {
        return Err(format!("{source} 返回 HTTP {}", response.status()));
    }
    let payload: serde_json::Value = response
        .json()
        .await
        .map_err(|error| format!("解析 {source} 搜索结果失败：{error}"))?;
    Ok(parse_search_payload(&payload, source, base))
}

/// 搜索 npm 包：按用户配置的仓库顺序逐个尝试（默认 npmmirror 优先）。
///
/// 放宽规则说明：
/// - 某个仓库报错（超时 / 5xx）不算最终失败，继续试下一个候选；
/// - 某个仓库返回 0 条，也继续试下一个（这就是「搜不到再走下一个仓库」）；
/// - 所有仓库都通但都没有结果 → 返回空列表（前端显示「没有匹配的包」，与后端无关）；
/// - 所有仓库都失败 → 返回合并后的错误，前端在面板内展示，不会伪装成「没有这个包」。
#[tauri::command]
pub(crate) async fn search_npm_packages(
    app: AppHandle,
    query: String,
    limit: Option<u32>,
) -> Result<Vec<NpmPackageHit>, String> {
    let text = query.trim().to_string();
    if text.is_empty() {
        return Ok(Vec::new());
    }
    let registries = enabled_registries(&app)?;
    let size = limit.unwrap_or(NPM_PAGE_SIZE).clamp(1, 50);
    let client = npm_client(Duration::from_secs(15))?;
    let mut failures: Vec<String> = Vec::new();
    for registry in &registries {
        match search_one_registry(&client, &registry.url, &registry.name, &text, size).await {
            Ok(hits) if !hits.is_empty() => return Ok(hits),
            Ok(_) => continue,
            Err(error) => failures.push(error),
        }
    }
    if failures.len() == registries.len() {
        return Err(failures.join("；"));
    }
    Ok(Vec::new())
}

/// 在指定 registry 上解析 tarball 地址（`version` 为空时取 `dist-tags.latest`）。
async fn resolve_tarball_on(
    client: &reqwest::Client,
    base: &str,
    source: &str,
    name: &str,
    version: &str,
) -> Result<(String, String), String> {
    let url = if version.is_empty() {
        format!("{base}/{}", encode_package_path(name))
    } else {
        format!("{base}/{}/{}", encode_package_path(name), version)
    };
    let response = client
        .get(&url)
        .header(
            "Accept",
            "application/vnd.npm.install-v1+json, application/json",
        )
        .send()
        .await
        .map_err(|error| {
            format!("{source} 请求包信息失败：{}", describe_request_error(&error))
        })?;
    if !response.status().is_success() {
        return Err(format!("{source} 返回 HTTP {}（{name}）", response.status()));
    }
    let payload: serde_json::Value = response
        .json()
        .await
        .map_err(|error| format!("解析 {source} 包信息失败：{error}"))?;
    let (tarball, resolved_version) = if version.is_empty() {
        let latest = payload
            .get("dist-tags")
            .and_then(|value| value.get("latest"))
            .and_then(|value| value.as_str())
            .unwrap_or("")
            .to_string();
        if latest.is_empty() {
            return Err(format!("{source} 上没有 {name} 的正式版本"));
        }
        let tarball = payload
            .get("versions")
            .and_then(|value| value.get(&latest))
            .and_then(|value| value.get("dist"))
            .and_then(|value| value.get("tarball"))
            .and_then(|value| value.as_str())
            .unwrap_or("")
            .to_string();
        (tarball, latest)
    } else {
        let tarball = payload
            .get("dist")
            .and_then(|value| value.get("tarball"))
            .and_then(|value| value.as_str())
            .unwrap_or("")
            .to_string();
        (tarball, version.to_string())
    };
    if tarball.is_empty() || !tarball.starts_with("https://") {
        return Err(format!(
            "{source} 未提供 {name}@{resolved_version} 的安装包地址"
        ));
    }
    Ok((tarball, resolved_version))
}

/// 下载 npm 包 tarball 到本机缓存，返回本地绝对路径。
///
/// 解析顺序与搜索一致（用户配置的仓库顺序）：tarball 地址由命中的仓库给出，
/// 所以镜像命中时下载也走镜像 CDN，不会再回官网拉一遍。
///
/// 用途：安装成功后把这个包按「本地插件」上报管控端（管控端据此登记、再共享给别人）。
/// 下载失败不是安装失败——调用方按 best-effort 处理，失败就进待补报队列。
#[tauri::command]
pub(crate) async fn download_npm_package(
    app: AppHandle,
    name: String,
    version: String,
) -> Result<String, String> {
    let version = version.trim().to_string();
    if !is_safe_npm_name(&name) {
        return Err(format!("非法的 npm 包名：{name}"));
    }
    if !version.is_empty() && !is_safe_package_version(&version) {
        return Err(format!("非法的 npm 版本号：{version}"));
    }
    let registries = enabled_registries(&app)?;
    let meta_client = npm_client(Duration::from_secs(15))?;
    let mut failures: Vec<String> = Vec::new();
    let mut resolved: Option<(String, String)> = None;
    for registry in &registries {
        match resolve_tarball_on(
            &meta_client,
            &registry.url,
            &registry.name,
            &name,
            &version,
        )
        .await
        {
            Ok(found) => {
                resolved = Some(found);
                break;
            }
            Err(error) => failures.push(error),
        }
    }
    let Some((tarball_url, resolved_version)) = resolved else {
        return Err(failures.join("；"));
    };
    let download_client = npm_client(Duration::from_secs(120))?;
    let response = download_client
        .get(&tarball_url)
        .header("Accept", "application/octet-stream")
        .send()
        .await
        .map_err(|error| format!("下载 npm 包失败：{}", describe_request_error(&error)))?;
    if !response.status().is_success() {
        return Err(format!("下载 npm 包失败（HTTP {}）", response.status()));
    }
    if let Some(total) = response.content_length() {
        if total > MAX_TARBALL_BYTES {
            return Err("npm 包超过 64MB 上限，已取消下载".to_string());
        }
    }
    let bytes = response
        .bytes()
        .await
        .map_err(|error| format!("读取 npm 包失败：{error}"))?;
    if bytes.is_empty() {
        return Err("npm 包内容为空".to_string());
    }
    if bytes.len() as u64 > MAX_TARBALL_BYTES {
        return Err("npm 包超过 64MB 上限，已取消保存".to_string());
    }
    // 落盘目录与管控端下载的插件包共用 plugin_cache，便于统一清理。
    let dir = app
        .path()
        .app_data_dir()
        .map_err(|error| format!("定位缓存目录失败：{error}"))?
        .join("plugin_cache")
        .join("npm");
    fs::create_dir_all(&dir).map_err(|error| format!("创建缓存目录失败：{error}"))?;
    let safe_name: String = name
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.') {
                c
            } else {
                '_'
            }
        })
        .collect();
    let path = dir.join(format!("{safe_name}-{resolved_version}.tgz"));
    fs::write(&path, &bytes).map_err(|error| format!("写入 npm 包失败：{error}"))?;
    Ok(path.to_string_lossy().to_string())
}

/// 供「从 npm 安装 dsh 到本地目录」下拉使用的版本选项。
#[derive(Serialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
pub(crate) struct DshVersionOption {
    pub(crate) version: String,
    /// 发布时间（ISO 8601）；镜像缺字段时为空串。
    pub(crate) date: String,
    /// 预发布版本（版本号带 `-alpha/-beta/-rc` 等后缀）。
    pub(crate) prerelease: bool,
    /// 是否为 dist-tags.latest 指向的版本。
    pub(crate) latest: bool,
    /// 是否落在当前客户端的兼容区间内。仅用于界面提示，不阻止安装。
    pub(crate) compatible: bool,
}

/// 在指定仓库上拉取 `@deepseek-ai/dsh` 的完整元数据并解析版本列表。
///
/// 必须请求完整 JSON（`Accept: application/json`）：精简元数据
/// （install-v1）不含 `time` 字段，拿不到发布时间。
async fn fetch_dsh_versions_on(
    client: &reqwest::Client,
    base: &str,
) -> Result<Vec<DshVersionOption>, String> {
    let url = format!("{}/{}", base, encode_package_path(DSH_PACKAGE));
    let response = client
        .get(&url)
        .header("Accept", "application/json")
        .send()
        .await
        .map_err(|error| format!("请求 dsh 版本元数据失败：{}", describe_request_error(&error)))?;
    if !response.status().is_success() {
        return Err(format!("dsh 版本元数据返回 HTTP {}", response.status()));
    }
    let payload: serde_json::Value = response
        .json()
        .await
        .map_err(|error| format!("解析 dsh 版本元数据失败：{error}"))?;

    let latest = payload
        .get("dist-tags")
        .and_then(|tags| tags.get("latest"))
        .and_then(|value| value.as_str())
        .unwrap_or("")
        .to_string();
    let time = payload.get("time").and_then(|value| value.as_object());
    let versions = payload
        .get("versions")
        .and_then(|value| value.as_object());

    let mut options = Vec::new();
    if let Some(versions) = versions {
        for (version, _meta) in versions {
            // npm 元数据的 key 本身是合法 semver，这里再挡一次异常值。
            if !is_safe_package_version(version) {
                continue;
            }
            let date = time
                .and_then(|map| map.get(version))
                .and_then(|value| value.as_str())
                .unwrap_or("")
                .to_string();
            options.push(DshVersionOption {
                version: version.clone(),
                date,
                prerelease: version.contains('-'),
                latest: version.as_str() == latest,
                compatible: is_compatible_dsh_version(version),
            });
        }
    }
    Ok(options)
}

/// 列出可安装的 dsh 版本：按用户启用的 npm 仓库顺序尝试（默认 npmmirror 优先），
/// 第一个成功返回非空列表的仓库即停止；全部失败时合并错误信息。
#[tauri::command]
pub(crate) async fn list_dsh_versions_for_install(
    app: AppHandle,
) -> Result<Vec<DshVersionOption>, String> {
    let registries = enabled_registries(&app)?;
    let client = npm_client(Duration::from_secs(20))?;
    let mut failures: Vec<String> = Vec::new();

    for registry in &registries {
        match fetch_dsh_versions_on(&client, &registry.url).await {
            Ok(mut options) if !options.is_empty() => {
                // 发布时间新的在前；时间缺失的排最后，同时间用版本号字典序兜底。
                options.sort_by(|a, b| match (a.date.is_empty(), b.date.is_empty()) {
                    (true, true) => b.version.cmp(&a.version),
                    (true, false) => std::cmp::Ordering::Greater,
                    (false, true) => std::cmp::Ordering::Less,
                    _ => b.date
                        .cmp(&a.date)
                        .then_with(|| b.version.cmp(&a.version)),
                });
                return Ok(options);
            }
            Ok(_) => failures.push(format!("{} 上没有可用版本", registry.name)),
            Err(error) => failures.push(error),
        }
    }
    Err(failures.join("；"))
}

#[cfg(test)]
mod tests {
    use super::{
        encode_package_path, is_safe_npm_name, normalize_registry_url, parse_search_payload,
        sanitize_registry_config,
    };
    use crate::models::{NpmRegistry, NpmRegistryConfig};

    #[test]
    fn package_names_are_validated() {
        assert!(is_safe_npm_name("lodash"));
        assert!(is_safe_npm_name("@deepseek-ai/dsh-base"));
        assert!(is_safe_npm_name("dsh-wall.notifier"));
        assert!(!is_safe_npm_name(""));
        assert!(!is_safe_npm_name("../etc/passwd"));
        assert!(!is_safe_npm_name("a/b/c"));
        assert!(!is_safe_npm_name("bad name"));
        assert!(!is_safe_npm_name("na\u{0}me"));
    }

    #[test]
    fn scoped_names_are_path_encoded() {
        assert_eq!(encode_package_path("@scope/pkg"), "@scope%2fpkg");
        assert_eq!(encode_package_path("lodash"), "lodash");
    }

    #[test]
    fn default_config_prefers_npmmirror_then_official() {
        // 默认口径：先镜像后官网。顺序改动会让国内用户的搜索重新变慢，必须有测试兜住。
        let config = NpmRegistryConfig::default();
        assert_eq!(config.registries[0].id, "npmmirror");
        assert_eq!(config.registries[0].url, "https://registry.npmmirror.com");
        assert_eq!(config.registries[1].id, "npmjs");
        assert_eq!(config.registries[1].url, "https://registry.npmjs.org");
        assert!(config.registries.iter().all(|item| item.enabled && item.builtin));
    }

    #[test]
    fn registry_urls_must_be_https_roots() {
        assert_eq!(
            normalize_registry_url(" https://registry.npmmirror.com/ ").unwrap(),
            "https://registry.npmmirror.com"
        );
        assert_eq!(
            normalize_registry_url("https://npm.internal.example:8081").unwrap(),
            "https://npm.internal.example:8081"
        );
        assert!(normalize_registry_url("http://registry.npmmirror.com").is_err());
        assert!(normalize_registry_url("https://registry.npmmirror.com/api").is_err());
        assert!(normalize_registry_url("https://registry.npmmirror.com?x=1").is_err());
        assert!(normalize_registry_url("").is_err());
        assert!(normalize_registry_url("https://").is_err());
    }

    #[test]
    fn sanitize_keeps_user_order_and_drops_duplicates() {
        let config = NpmRegistryConfig {
            registries: vec![
                NpmRegistry {
                    id: "npmjs".to_string(),
                    name: "官方".to_string(),
                    url: "https://registry.npmjs.org".to_string(),
                    enabled: true,
                    builtin: true,
                },
                NpmRegistry {
                    id: "npmmirror".to_string(),
                    name: "".to_string(),
                    url: "https://registry.npmmirror.com/".to_string(),
                    enabled: false,
                    builtin: true,
                },
                // 重复地址：应被丢弃
                NpmRegistry {
                    id: "dup".to_string(),
                    name: "dup".to_string(),
                    url: "https://registry.npmjs.org".to_string(),
                    enabled: true,
                    builtin: false,
                },
                // 非法地址：应被丢弃
                NpmRegistry {
                    id: "bad".to_string(),
                    name: "bad".to_string(),
                    url: "http://insecure.example".to_string(),
                    enabled: true,
                    builtin: false,
                },
            ],
        };
        let cleaned = sanitize_registry_config(&config);
        assert_eq!(cleaned.registries.len(), 2);
        // 用户调整过的顺序必须保留（这里把官网提到了第一位）。
        assert_eq!(cleaned.registries[0].id, "npmjs");
        assert_eq!(cleaned.registries[1].id, "npmmirror");
        // 名字为空时回落到域名，且禁用状态被保留。
        assert_eq!(cleaned.registries[1].name, "registry.npmmirror.com");
        assert!(!cleaned.registries[1].enabled);
    }

    #[test]
    fn mirror_payload_without_links_still_maps_to_npm_page() {
        // npmmirror 的 search 响应没有 links 字段，author 也可能落在 maintainers 上。
        let payload: serde_json::Value = serde_json::json!({
            "objects": [{
                "package": {
                    "name": "markdown",
                    "version": "0.5.0",
                    "description": "A sensible Markdown parser",
                    "date": "2013-07-26T09:48:28.000Z",
                    "keywords": ["markdown", "ast"],
                    "maintainers": [{ "username": "ashb" }]
                }
            }]
        });
        let hits = parse_search_payload(&payload, "npmmirror", "https://registry.npmmirror.com");
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].name, "markdown");
        assert_eq!(hits[0].author, "ashb");
        assert_eq!(hits[0].source, "npmmirror");
        assert_eq!(hits[0].registry_url, "https://registry.npmmirror.com");
        assert_eq!(hits[0].npm_url, "https://www.npmjs.com/package/markdown");
    }

    #[test]
    fn official_payload_prefers_publisher_and_links() {
        let payload: serde_json::Value = serde_json::json!({
            "objects": [{
                "package": {
                    "name": "markdown-it",
                    "version": "15.0.3",
                    "description": "Markdown parser",
                    "date": "2026-10-16T01:25:15.000Z",
                    "publisher": { "username": "vitaly" },
                    "links": { "npm": "https://www.npmjs.com/package/markdown-it" }
                }
            }]
        });
        let hits = parse_search_payload(&payload, "npmjs", "https://registry.npmjs.org");
        assert_eq!(hits[0].author, "vitaly");
        assert_eq!(hits[0].source, "npmjs");
        assert_eq!(hits[0].registry_url, "https://registry.npmjs.org");
        assert_eq!(hits[0].npm_url, "https://www.npmjs.com/package/markdown-it");
    }
}