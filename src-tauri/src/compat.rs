//! 版本不兼容回调。
//!
//! 客户端安装配方时，如果 dsh 以
//! `Plugin foo@1.0.0 is incompatible with dsh 0.2.2-rc.5: peerDependencies {...}` 拒绝安装，
//! 说明**管控端配的版本区间和本机运行时对不上**，只在前端弹一句报错毫无意义——每个用户
//! 都会撞一次同样的墙。这里把冲突事实回传给管控端，由它生成建议改法并交管理员审核，
//! 审核通过才会改公共配置。客户端只上报、不写数据，避免任意终端回写公共目录。

use serde_json::json;
use tauri::AppHandle;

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
) {
    let rejections = parse_rejections(output);
    if rejections.is_empty() || target_code.trim().is_empty() {
        return;
    }
    let runtime = rejections
        .iter()
        .map(|r| r.runtime.as_str())
        .find(|v| !v.is_empty())
        .unwrap_or("")
        .to_string();
    if runtime.is_empty() {
        return;
    }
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
        "comment": "客户端安装时被 dsh 拒绝（版本不兼容），由桌面端自动上报。",
    });
    let cfg = crate::cloud::load_cloud_config(app);
    if cfg.base_url.trim().is_empty() {
        return;
    }
    // 服务端只回 ApiResult.success(data=CompatFixVO)，这里不关心返回体，容忍空 data。
    let _ = crate::cloud::cloud_post_optional::<serde_json::Value>(
        &cfg,
        "/api/v1/compat/fix-request/report",
        body,
    )
    .await;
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
}
