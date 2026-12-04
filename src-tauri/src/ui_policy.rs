use serde::{Deserialize, Serialize};
use tauri::AppHandle;

/// 客户端界面策略：分页档位。
///
/// <p>口径由管控端「通用配置」下发（每页候选行数 / 最大每页条数），客户端不写死一套自己的
/// 分页；拿不到时前端退回本地默认（10/20/50），所以这里返回 `Option` 而不是报错——分页
/// 这种展示细节不该因为后端旧版本或网络抖动让面板打不开。
#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct UiPolicy {
    #[serde(default)]
    pub page_size_options: Vec<i32>,
    #[serde(default)]
    pub default_page_size: i32,
    #[serde(default)]
    pub max_page_size: i32,
}

/// 读一次当前分页口径；云端不可达 / 后端没这个接口都返回 None。
#[tauri::command]
pub(crate) async fn ui_policy(app: AppHandle) -> Option<UiPolicy> {
    crate::cloud::cloud_ui_policy(&app).await
}
