//! Langfuse AI 可观测配置与 dsh 进程环境变量注入。
//!
//! 桌面端只负责：持久化用户在设置页填写的 Langfuse 配置，并在启动 dsh 时
//! 把这些配置 + 多租户上下文（profile / workspace / clientId）作为环境变量
//! 注入 dsh 进程。真正的 trace 埋点由 `@sduwall/dsh-langfuse` 插件在 dsh 的
//! telemetry seam 上完成；桌面壳拿不到 prompt/completion，不做埋点。
//!
//! 密钥写入本地配置文件（app_data_dir），不进 patch、不进日志。

use crate::prelude::*;

const LANGFUSE_CONFIG_FILE: &str = "langfuse-config.json";

/// Langfuse 共享模式。DISABLED 不注入密钥环境变量，插件走 fail-safe 不构造 transport。
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub(crate) enum LangfuseMode {
    Full,
    FeedbackOnly,
    Disabled,
}

impl Default for LangfuseMode {
    fn default() -> Self {
        LangfuseMode::Disabled
    }
}

impl LangfuseMode {
    fn as_env(&self) -> &'static str {
        match self {
            LangfuseMode::Full => "FULL",
            LangfuseMode::FeedbackOnly => "FEEDBACK_ONLY",
            LangfuseMode::Disabled => "DISABLED",
        }
    }
}

/// 设置页可编辑的 Langfuse 配置。缺省全关，保持历史行为（不上传任何 trace）。
#[derive(Serialize, Deserialize, Clone, Debug)]
pub(crate) struct LangfuseConfig {
    #[serde(default)]
    pub(crate) enabled: bool,
    #[serde(default)]
    pub(crate) mode: LangfuseMode,
    /// Langfuse 服务地址（公有云留空用默认，私有化填完整 host）。
    #[serde(default)]
    pub(crate) host: String,
    #[serde(default)]
    pub(crate) public_key: String,
    #[serde(default)]
    pub(crate) secret_key: String,
    /// 是否上报 prompt / system prompt / tool schemas（默认否，隐私优先）。
    #[serde(default)]
    pub(crate) include_input: bool,
}

impl Default for LangfuseConfig {
    fn default() -> Self {
        LangfuseConfig {
            enabled: false,
            mode: LangfuseMode::Disabled,
            host: String::new(),
            public_key: String::new(),
            secret_key: String::new(),
            include_input: false,
        }
    }
}

fn config_path(app: &AppHandle) -> Result<PathBuf, String> {
    let dir = app
        .path()
        .app_data_dir()
        .map_err(|error| format!("定位 Langfuse 配置目录失败：{error}"))?;
    if !dir.exists() {
        fs::create_dir_all(&dir)
            .map_err(|error| format!("创建 Langfuse 配置目录失败：{error}"))?;
    }
    Ok(dir.join(LANGFUSE_CONFIG_FILE))
}

/// 读取配置；文件缺失或损坏时按默认（关闭）处理，绝不阻塞启动。
pub(crate) fn load_config(app: &AppHandle) -> LangfuseConfig {
    let Ok(path) = config_path(app) else {
        return LangfuseConfig::default();
    };
    match fs::read_to_string(&path) {
        Ok(text) => serde_json::from_str(text.trim()).unwrap_or_default(),
        Err(_) => LangfuseConfig::default(),
    }
}

fn save_config(app: &AppHandle, config: &LangfuseConfig) -> Result<(), String> {
    let path = config_path(app)?;
    let json =
        serde_json::to_string_pretty(config).map_err(|error| format!("序列化 Langfuse 配置失败：{error}"))?;
    fs::write(&path, format!("{json}\n")).map_err(|error| format!("写入 Langfuse 配置失败：{error}"))
}

#[tauri::command]
pub(crate) fn get_langfuse_config(app: AppHandle) -> LangfuseConfig {
    load_config(&app)
}

#[tauri::command]
pub(crate) fn set_langfuse_config(
    app: AppHandle,
    config: LangfuseConfig,
) -> Result<LangfuseConfig, String> {
    // 开启但没填密钥属于无效配置，直接拒绝，避免插件在 FULL 模式 fail-loud 崩溃。
    if config.enabled
        && config.mode != LangfuseMode::Disabled
        && (config.public_key.trim().is_empty() || config.secret_key.trim().is_empty())
    {
        return Err("启用 Langfuse 需要填写 Public Key 与 Secret Key。".to_string());
    }
    let normalized = LangfuseConfig {
        enabled: config.enabled,
        mode: config.mode,
        host: config.host.trim().trim_end_matches('/').to_string(),
        public_key: config.public_key.trim().to_string(),
        secret_key: config.secret_key.trim().to_string(),
        include_input: config.include_input,
    };
    save_config(&app, &normalized)?;
    Ok(normalized)
}

/// 构造注入 dsh 进程的环境变量。
///
/// - 多租户上下文（DSH_*）始终注入，即使 Langfuse 关闭也无害（其他插件可用）。
/// - LANGFUSE_* 仅在 enabled 且 mode != DISABLED 时注入；host 留空不注入，
///   让插件用其默认值（cloud.langfuse.com）。
pub(crate) fn langfuse_env_vars(
    app: &AppHandle,
    profile: &str,
    workspace_code: &str,
    client_id: &str,
) -> Vec<(String, String)> {
    let mut vars = vec![
        ("DSH_PROFILE".to_string(), profile.to_string()),
        ("DSH_WORKSPACE_CODE".to_string(), workspace_code.to_string()),
        ("DSH_CLIENT_ID".to_string(), client_id.to_string()),
    ];
    let config = load_config(app);
    if !config.enabled || config.mode == LangfuseMode::Disabled {
        return vars;
    }
    vars.push(("LANGFUSE_TELEMETRY_MODE".to_string(), config.mode.as_env().to_string()));
    if !config.host.is_empty() {
        vars.push(("LANGFUSE_HOST".to_string(), config.host));
    }
    vars.push(("LANGFUSE_PUBLIC_KEY".to_string(), config.public_key));
    vars.push(("LANGFUSE_SECRET_KEY".to_string(), config.secret_key));
    if config.include_input {
        vars.push(("LANGFUSE_INCLUDE_GENERATION_INPUT".to_string(), "1".to_string()));
    }
    vars
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn disabled_config_injects_only_context() {
        let config = LangfuseConfig::default();
        assert!(!config.enabled);
        assert_eq!(config.mode, LangfuseMode::Disabled);
    }

    #[test]
    fn mode_env_mapping() {
        assert_eq!(LangfuseMode::Full.as_env(), "FULL");
        assert_eq!(LangfuseMode::FeedbackOnly.as_env(), "FEEDBACK_ONLY");
        assert_eq!(LangfuseMode::Disabled.as_env(), "DISABLED");
    }

    #[test]
    fn serde_roundtrip() {
        let json = r#"{"enabled":true,"mode":"FEEDBACK_ONLY","host":"https://lf.example.com","public_key":"pk","secret_key":"sk","include_input":true}"#;
        let config: LangfuseConfig = serde_json::from_str(json).unwrap();
        assert!(config.enabled);
        assert_eq!(config.mode, LangfuseMode::FeedbackOnly);
        assert_eq!(config.host, "https://lf.example.com");
        assert!(config.include_input);
    }
}
