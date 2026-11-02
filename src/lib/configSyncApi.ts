// 配置云同步 API：复用 dsh-manager 的 /api/v1/client/config/sync 端点。
// 底层 Tauri 命令（config_sync_upload / config_sync_download / get_device_id）由 sync.rs 提供，
// 走云端 Bearer 鉴权；上传前已在桌面端用 AES-256-GCM 加密，服务端只存密文。
import { invoke } from "./tauri";

export interface ConfigSyncDownloadResult {
  /** 解密后的应用偏好键值对（含 null 表示应删除该键） */
  prefs: Record<string, string | null>;
  /** 还原的 profile 数量 */
  profileCount: number;
  /** 云端记录的备份时间（yyyy-MM-dd HH:mm:ss 字符串） */
  updatedAt: string;
}

/** 上传加密配置包，返回云端接收时戳（yyyy-MM-dd HH:mm:ss）。 */
export async function configSyncUpload(prefsJson: string): Promise<string> {
  return (await invoke<string>("config_sync_upload", { prefsJson })) as string;
}

/** 下载并解密本机配置备份。 */
export async function configSyncDownload(): Promise<ConfigSyncDownloadResult> {
  const raw = (await invoke<string>("config_sync_download")) as string;
  return JSON.parse(raw) as ConfigSyncDownloadResult;
}

/** 返回稳定设备指纹（与同步使用的 deviceId 一致），用于 UI 展示「当前设备」。 */
export async function getDeviceId(): Promise<string> {
  return (await invoke<string>("get_device_id")) as string;
}
