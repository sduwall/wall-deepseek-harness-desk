//! 版本不兼容回调。
//!
//! 客户端安装配方时，如果 dsh 以
//! `Plugin foo@1.0.0 is incompatible with dsh 0.2.2-rc.5: peerDependencies {...}` 拒绝安装，
//! 说明**管控端配的版本区间和本机运行时对不上**，只在前端弹一句报错毫无意义——每个用户
//! 都会撞一次同样的墙。这里把冲突事实回传给管控端，由它生成建议改法并交管理员审核，
//! 审核通过才会改公共配置。客户端只上报、不写数据，避免任意终端回写公共目录。
//!
//! 两条上报链路：
//! 1. **配方（RECIPE）**：导入配方时装插件被 dsh 明确拒绝，见 [`report_install_compat`]；
//! 2. **工作台（WORKSPACE）**：切到工作台后 dsh 启动时跳过 / 拒绝某些插件包
//!    （`skipping profile bundle "..."`、`is incompatible with dsh`），说明该工作台
//!    配的插件在本机运行时版本上装不上，见 [`report_workspace_incompatibility`]。
//!
//! 撤回（客户端撤单）走 [`CompatFixTicket`] 的 id，见 [`compat_fix_withdraw`]。

use serde::{Deserialize, Serialize};
use serde_json::json;
use tauri::AppHandle;

/// 管控端 `CompatFixVO` 里客户端关心的字段（其余字段忽略）。
#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct CompatFixTicket {
    pub id: i64,
    /// PENDING / APPROVED / APPLIED / APPLY_FAILED / REJECTED / WITHDRAWN / EXPIRED。
    #[serde(default)]
    pub status: String,
    #[serde(default)]
    pub target_type: String,
    #[serde(default)]
    pub target_code: String,
    #[serde(default)]
    pub runtime_version: String,
    #[serde(default)]
    pub report_count: i64,
    #[serde(default)]
    pub affected_clients: i64,
    /// 创建 / 最近更新时间（后端 LocalDateTime 序列化成 ISO 字符串），列表页展示用。
    #[serde(default)]
    pub create_time: Option<String>,
    #[serde(default)]
    pub update_time: Option<String>,
}

/// 本机工单分页结果（对应后端 `PageResult<CompatFixVO>`）。
#[derive(Debug, Clone, Deserialize, Serialize)]
pub(crate) struct CompatFixTicketPage {
    #[serde(default)]
    pub list: Vec<CompatFixTicket>,
    #[serde(default)]
    pub total: i64,
    #[serde(default)]
    pub page: i32,
    #[serde(default)]
    pub size: i32,
}

/// 从 dsh 输出里解析出的一条版本拒绝记录。
pub(crate) struct Rejection {
    /// 被拒的插件，通常是 `name@version`。
    pub plugin: String,
    /// dsh 报出的运行时版本。
    pub runtime: String,
    /// 该插件在 peerDependencies 里对 dsh 系包的要求。
    pub required_range: String,
    /// 原始行，供管理员判断。
    pub raw: String,
}

/// 只认「明确拒绝」的行：`installation rejected` 或非 warning 的 `is incompatible with dsh`。
/// dsh 对部分插件只打 warning 仍继续安装，那种情况不该开单。
pub(crate) fn parse_rejections(output: &str) -> Vec<Rejection> {
    let mut out: Vec<Rejection> = Vec::new();
    for line in output.lines().map(str::trim) {
        if line.contains("is incompatible with dsh") && line.contains("warning:") {
            continue;
        }
        let rejected = line.contains("installation rejected")
            || line.contains("is incompatible with dsh");
        if !rejected {
            continue;
        }
        let plugin = line
            .split_once("Plugin ")
            .map(|(_, rest)| rest.split(" is incompatible").next().unwrap_or(rest))
            .unwrap_or("")
            .trim()
            .to_string();
        let runtime = line
            .split_once("is incompatible with dsh ")
            .map(|(_, rest)| rest.split(&[':', ' '][..]).next().unwrap_or(rest))
            .unwrap_or("")
            .trim()
            .to_string();
        let peers = line
            .split_once("peerDependencies ")
            .map(|(_, rest)| rest.split(". Running it").next().unwrap_or(rest))
            .unwrap_or("")
            .trim()
            .to_string();
        // peer 里对 dsh 运行时本身的要求才是「区间」；其它 peer 只说明它要求哪个 dsh 包。
        let required_range = ["@deepseek-ai/dsh-shell-env", "dsh-system-prompt"]
            .iter()
            .find_map(|key| {
                peers
                    .split_once(&format!("\"{key}\":"))
                    .map(|(_, rest)| rest.trim().trim_matches(|c| c == '"' || c == '}').trim().to_string())
            })
            .filter(|range| !range.is_empty())
            .unwrap_or_else(|| "unknown".to_string());
        if plugin.is_empty() || out.iter().any(|r| r.plugin == plugin) {
            continue;
        }
        out.push(Rejection {
            plugin,
            runtime,
            required_range,
            raw: line.chars().take(500).collect(),
        });
    }
    out
}

/// 解析 dsh 启动期「跳过不兼容插件包」的行。
///
/// dsh 遇到与本机运行时不兼容的 profile bundle 时不会让进程退出，只在 stderr 打印
/// `skipping profile bundle "<name>"` 后继续启动。对用户来说表现为「工作台配的插件
/// 没生效」，对管控端来说则是「这个工作台的版本区间配错了」——同样该开单。
///
/// 这类行拿不到 peer 要求区间（dsh 没打印），`required_range` 记为 `unknown`，
/// 建议改法由服务端按运行时版本推区间。
pub(crate) fn parse_skipped_bundles(output: &str) -> Vec<Rejection> {
    let mut out: Vec<Rejection> = Vec::new();
    for line in output.lines().map(str::trim) {
        let Some((_, rest)) = line.split_once("skipping profile bundle") else {
            continue;
        };
        // 名字可能带引号（"name" / 'name'），也可能裸写。
        let name = rest
            .split_once('"')
            .and_then(|(_, tail)| tail.split_once('"').map(|(name, _)| name))
            .or_else(|| {
                rest.split_once('\'')
                    .and_then(|(_, tail)| tail.split_once('\'').map(|(name, _)| name))
            })
            .unwrap_or_else(|| {
                rest.trim_start_matches(|c: char| c == ':' || c.is_whitespace())
                    .split_whitespace()
                    .next()
                    .unwrap_or("")
            })
            .trim()
            .to_string();
        if name.is_empty() || out.iter().any(|r| r.plugin == name) {
            continue;
        }
        out.push(Rejection {
            plugin: name,
            runtime: String::new(),
            required_range: "unknown".to_string(),
            raw: line.chars().take(500).collect(),
        });
    }
    out
}

/// 把一次安装失败上报给管控端（best-effort：失败只记日志，不影响安装流程本身）。
///
/// `target_type` 为 RECIPE 或 WORKSPACE，`target_code` 是配方码/工作台码——用码而不是 id，
/// 管控端才能跨环境定位；`profile` 是本次落地的 dsh profile 名。
pub(crate) async fn report_install_compat(
    app: &AppHandle,
    target_type: &str,
    target_code: &str,
    profile: &str,
    output: &str,
) -> Option<CompatFixTicket> {
    let rejections = parse_rejections(output);
    if rejections.is_empty() || target_code.trim().is_empty() {
        return None;
    }
    let runtime = rejections
        .iter()
        .map(|r| r.runtime.as_str())
        .find(|v| !v.is_empty())
        .unwrap_or("")
        .to_string();
    if runtime.is_empty() {
        return None;
    }
    submit(
        app,
        target_type,
        target_code,
        profile,
        &runtime,
        &rejections,
        "客户端安装时被 dsh 拒绝（版本不兼容），由桌面端自动上报。",
    )
    .await
}

/// 工作台生效后 dsh 启动期跳过/拒绝插件包 → 按 WORKSPACE 上报。
///
/// 与配方链路分开的原因：工作台不「装」插件，只是把 profile 的插件集合裁剪后生效；
/// 不兼容的信号出现在 dsh 启动的 stderr 里，而不是安装命令的退出码上。
pub(crate) async fn report_workspace_incompatibility(
    app: &AppHandle,
    output: &str,
    profile: &str,
    workspace_code: &str,
) -> Option<CompatFixTicket> {
    let workspace_code = workspace_code.trim();
    if workspace_code.is_empty() {
        return None;
    }
    let mut rejections = parse_rejections(output);
    for skipped in parse_skipped_bundles(output) {
        if rejections.iter().all(|r| r.plugin != skipped.plugin) {
            rejections.push(skipped);
        }
    }
    if rejections.is_empty() {
        return None;
    }
    let runtime = rejections
        .iter()
        .map(|r| r.runtime.as_str())
        .find(|v| !v.is_empty())
        .map(str::to_string)
        // dsh 只说「跳过」时拿不到它自己的版本，用本机托管的运行时版本兜底。
        .or_else(|| crate::dsh::managed_dsh_version(Some(app)))
        .unwrap_or_default();
    if runtime.is_empty() {
        return None;
    }
    submit(
        app,
        "WORKSPACE",
        workspace_code,
        profile,
        &runtime,
        &rejections,
        "工作台生效后 dsh 启动时跳过/拒绝插件（版本不兼容），由桌面端自动上报。",
    )
    .await
}

async fn submit(
    app: &AppHandle,
    target_type: &str,
    target_code: &str,
    profile: &str,
    runtime: &str,
    rejections: &[Rejection],
    comment: &str,
) -> Option<CompatFixTicket> {
    let issues: Vec<serde_json::Value> = rejections
        .iter()
        .map(|r| {
            json!({
                "spec": r.plugin,
                "requiredRange": r.required_range,
                "errorMessage": r.raw,
            })
        })
        .collect();
    let body = json!({
        "targetType": target_type,
        "targetCode": target_code,
        "profileCode": profile,
        "clientId": crate::cloud::local_client_id(app),
        "clientUser": crate::cloud::local_user_name(),
        "runtimeVersion": runtime,
        "issues": issues,
        "comment": comment,
    });
    let cfg = crate::cloud::load_cloud_config(app);
    if cfg.base_url.trim().is_empty() {
        return None;
    }
    // 服务端只回 ApiResult.success(data=CompatFixVO)，这里不关心返回体，容忍空 data。
    crate::cloud::cloud_post_optional::<CompatFixTicket>(
        &cfg,
        "/api/v1/compat/fix-request/report",
        body,
    )
    .await
    .ok()
    .flatten()
}

/// 查该目标最近一张工单（含状态、上报次数），供 UI 显示「待审核 / 已生效 / 已驳回」。
#[tauri::command]
pub(crate) async fn compat_fix_ticket(
    app: AppHandle,
    target_type: String,
    target_code: String,
) -> Option<CompatFixTicket> {
    crate::cloud::cloud_compat_ticket(&app, &target_type, &target_code).await
}

/// 客户端撤单：只有 PENDING 能撤（服务端校验），撤掉后管理员不会再看到这张单。
#[tauri::command]
pub(crate) async fn compat_fix_withdraw(
    app: AppHandle,
    id: i64,
) -> Result<CompatFixTicket, String> {
    crate::cloud::cloud_compat_withdraw(&app, id).await
}

/// 本机上报过的全部工单（分页），供「我的版本修正工单」面板用。
///
/// <p>`status` 传 ALL 或不传即全部状态；页码从 1 开始，`size` 会被服务端夹到 1~100。
#[tauri::command]
pub(crate) async fn compat_fix_mine(
    app: AppHandle,
    page: Option<u32>,
    size: Option<u32>,
    status: Option<String>,
) -> Result<CompatFixTicketPage, String> {
    crate::cloud::cloud_compat_mine(
        &app,
        page.unwrap_or(1),
        size.unwrap_or(10),
        status.as_deref(),
    )
    .await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_rejection_line() {
        let out = "dsh: installation rejected: Plugin dsh-client-info@0.1.0 is incompatible with dsh 0.2.0-rc.2: peerDependencies {\"@deepseek-ai/dsh-settings\":\"^0.1.0-rc.6\"}. Running it may cause crashes.\n";
        let list = parse_rejections(out);
        assert_eq!(list.len(), 1);
        assert_eq!(list[0].plugin, "dsh-client-info@0.1.0");
        assert_eq!(list[0].runtime, "0.2.0-rc.2");
    }

    #[test]
    fn ignores_warning_only_lines() {
        let out = "dsh: warning: Plugin a@1 is incompatible with dsh 0.2.0-rc.2: peerDependencies {}.";
        assert!(parse_rejections(out).is_empty());
    }

    #[test]
    fn parses_skipped_bundle_lines() {
        let out = "dsh: skipping profile bundle \"dsh-client-info\" (incompatible with this dsh)\n\
                   dsh: skipping profile bundle 'wall-market'\n";
        let list = parse_skipped_bundles(out);
        assert_eq!(list.len(), 2);
        assert_eq!(list[0].plugin, "dsh-client-info");
        assert_eq!(list[0].required_range, "unknown");
        assert_eq!(list[1].plugin, "wall-market");
    }

    #[test]
    fn dedupes_skipped_bundle_repeated_each_restart() {
        let out = "dsh: skipping profile bundle \"a\"\ndsh: skipping profile bundle \"a\"\n";
        assert_eq!(parse_skipped_bundles(out).len(), 1);
    }
}
