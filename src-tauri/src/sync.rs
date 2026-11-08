//! C1 配置云同步：设备端 AES-256-GCM 加密，仅上传/下载密文，服务端不解密（零信任）。
//!
//! 设备密钥持久化于 `app_data_dir/config_sync.key`，永不上云、不离开本机；
//! 因此只有持有同一密钥的设备（即同一台机器）才能解密恢复，天然满足「仅同设备恢复」。

use crate::cloud::{
    cloud_get_optional, cloud_post_optional, load_cloud_config, local_client_id,
};
use crate::dsh::{build_config_payload, restore_config_payload};
use base64::engine::general_purpose::STANDARD as B64;
use base64::Engine;
use ring::aead::{Aad, AES_256_GCM, LessSafeKey, Nonce, UnboundKey};
use ring::rand::{SecureRandom, SystemRandom};
use std::fs;
use std::path::PathBuf;
use tauri::{AppHandle, Manager};

const SYNC_VERSION: &str = "1";
const ALGORITHM: &str = "AES-256-GCM";
const DEVICE_KEY_FILE: &str = "config_sync.key";

fn device_key_path(app: &AppHandle) -> Result<PathBuf, String> {
    app.path()
        .app_data_dir()
        .map(|p| p.join(DEVICE_KEY_FILE))
        .map_err(|e| format!("定位设备密钥目录失败：{e}"))
}

/// 加载或生成 32 字节设备密钥（AES-256）。密钥永不上云、不离开本机。
fn load_or_create_device_key(app: &AppHandle) -> Result<Vec<u8>, String> {
    let p = device_key_path(app)?;
    if let Ok(bytes) = fs::read(&p) {
        if bytes.len() == 32 {
            return Ok(bytes);
        }
    }
    let mut key = [0u8; 32];
    SystemRandom::new()
        .fill(&mut key)
        .map_err(|e| format!("生成设备密钥失败：{e}"))?;
    if let Some(parent) = p.parent() {
        let _ = fs::create_dir_all(parent);
    }
    fs::write(&p, &key).map_err(|e| format!("写入设备密钥失败：{e}"))?;
    Ok(key.to_vec())
}

/// AES-256-GCM 加密，返回 (nonce_base64, cipher_base64)。
/// 每次调用生成随机 12 字节 nonce，密文末尾附带 16 字节 GMAC 标签。
fn aes_encrypt(key: &[u8], plaintext: &[u8]) -> Result<(String, String), String> {
    let unbound =
        UnboundKey::new(&AES_256_GCM, key).map_err(|_| "设备密钥长度非法（应为 32 字节）".to_string())?;
    let key = LessSafeKey::new(unbound);

    let rng = SystemRandom::new();
    let mut nonce_bytes = [0u8; 12];
    rng.fill(&mut nonce_bytes)
        .map_err(|e| format!("生成随机 nonce 失败：{e}"))?;
    let nonce = Nonce::try_assume_unique_for_key(&nonce_bytes)
        .map_err(|_| "nonce 构造失败".to_string())?;

    // in_out 先装明文，seal 后原地变为 密文 || 16 字节标签。
    let mut in_out = plaintext.to_vec();
    key.seal_in_place_append_tag(nonce, Aad::empty(), &mut in_out)
        .map_err(|_| "加密配置失败（AES-GCM seal 错误）".to_string())?;

    Ok((B64.encode(nonce_bytes), B64.encode(&in_out)))
}

/// AES-256-GCM 解密。密钥或密文不匹配（多半来自其他设备）时给出明确提示。
fn aes_decrypt(key: &[u8], nonce_b64: &str, cipher_b64: &str) -> Result<Vec<u8>, String> {
    let nonce_bytes = B64.decode(nonce_b64).map_err(|e| format!("nonce 解码失败：{e}"))?;
    let mut ct_tag = B64.decode(cipher_b64).map_err(|e| format!("密文解码失败：{e}"))?;
    if nonce_bytes.len() != 12 {
        return Err("nonce 长度非法（应为 12 字节）".to_string());
    }
    let nonce = Nonce::try_assume_unique_for_key(&nonce_bytes)
        .map_err(|_| "nonce 构造失败".to_string())?;
    let unbound =
        UnboundKey::new(&AES_256_GCM, key).map_err(|_| "设备密钥长度非法（应为 32 字节）".to_string())?;
    let key = LessSafeKey::new(unbound);
    let plaintext = key
        .open_in_place(nonce, Aad::empty(), &mut ct_tag)
        .map_err(|_| "解密失败：密钥或密文不匹配（很可能来自其他设备）".to_string())?;
    Ok(plaintext.to_vec())
}

/// 上传：收集本地配置 → 加密 → 上传密文。返回本地接收时间戳供前端展示「上次同步」。
#[tauri::command]
pub(crate) async fn config_sync_upload(
    app: AppHandle,
    prefs_json: String,
) -> Result<String, String> {
    let app_prefs: serde_json::Value = serde_json::from_str(&prefs_json)
        .unwrap_or(serde_json::Value::Object(Default::default()));
    let payload = build_config_payload(&app, &app_prefs)?;
    let plaintext = serde_json::to_vec(&payload).map_err(|e| format!("序列化配置失败：{e}"))?;

    let key = load_or_create_device_key(&app)?;
    let (nonce, cipher) = aes_encrypt(&key, &plaintext)?;

    let client_id = local_client_id(&app);
    let device_id = client_id.clone();
    let body = serde_json::json!({
        "clientId": client_id,
        "deviceId": device_id,
        "algorithm": ALGORITHM,
        "nonce": nonce,
        "cipherText": cipher,
        "version": SYNC_VERSION,
    });

    let cfg = load_cloud_config(&app);
    if cfg.base_url.trim().is_empty() {
        return Err("云端地址未配置".to_string());
    }
    // 容忍后端成功但 data 为 null（ApiResult.success()）的情况。
    cloud_post_optional::<serde_json::Value>(&cfg, "/api/v1/client/config/sync", body)
        .await?;

    Ok(chrono::Local::now().format("%Y-%m-%d %H:%M:%S").to_string())
}

/// 下载：拉取本机密文 → 解密 → 还原 profiles 与偏好。返回 { prefs, profile_count, updatedAt }。
#[tauri::command]
pub(crate) async fn config_sync_download(app: AppHandle) -> Result<String, String> {
    let cfg = load_cloud_config(&app);
    if cfg.base_url.trim().is_empty() {
        return Err("云端地址未配置".to_string());
    }
    let client_id = local_client_id(&app);
    let device_id = client_id.clone();
    let query = [("clientId", client_id.as_str()), ("deviceId", device_id.as_str())];

    // data 为 null 表示尚无备份；区分于真正的请求失败。
    let vo: Option<serde_json::Value> =
        cloud_get_optional(&cfg, "/api/v1/client/config/sync", &query).await?;
    let vo = match vo {
        Some(v) => v,
        None => return Err("云端尚无本机配置备份，请先备份。".to_string()),
    };

    let algorithm = vo.get("algorithm").and_then(|v| v.as_str()).unwrap_or("");
    let nonce = vo.get("nonce").and_then(|v| v.as_str()).unwrap_or("");
    let cipher_text = vo.get("cipherText").and_then(|v| v.as_str()).unwrap_or("");
    let updated_at = vo
        .get("updatedAt")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();

    if algorithm != ALGORITHM || nonce.is_empty() || cipher_text.is_empty() {
        return Err("云端配置格式不被支持。".to_string());
    }

    let key = load_or_create_device_key(&app)?;
    let plaintext = aes_decrypt(&key, nonce, cipher_text)?;
    let payload: serde_json::Value =
        serde_json::from_slice(&plaintext).map_err(|e| format!("解析云端配置失败：{e}"))?;

    let (prefs, profile_count) = restore_config_payload(&payload)?;

    // C1 scope：一并还原云端连接配置（仅本机恢复；URL 合法才还原，避免污染当前设置）。
    if let Some(cc) = payload.get("cloud_config").and_then(|v| v.as_object()) {
        let base_url = cc
            .get("base_url")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .trim()
            .to_string();
        if base_url.starts_with("http://") || base_url.starts_with("https://") {
            let token = cc
                .get("token")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_string();
            // 用户 ID / 名称属于本机身份，不随云端配置恢复覆盖（None = 保留本机设置）。
            let _ = crate::cloud::save_cloud_config(app.clone(), base_url, token, None, None);
        }
    }

    serde_json::to_string(&serde_json::json!({
        "prefs": prefs,
        "profile_count": profile_count,
        "updatedAt": updated_at,
    }))
    .map_err(|e| format!("序列化结果失败：{e}"))
}

/// 返回稳定设备指纹（与 config_sync 上传/下载使用的 deviceId 一致）。
/// 供前端「配置云同步」区块展示「当前设备」，明确「仅同设备可恢复」。
#[tauri::command]
pub(crate) fn get_device_id(app: AppHandle) -> String {
    crate::cloud::local_client_id(&app)
}
