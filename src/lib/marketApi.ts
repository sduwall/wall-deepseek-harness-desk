// 插件市场 API：复用 dsh-manager 的 /api/v1/capability/catalog/* 端点。
// 底层 Tauri 命令（cloud_capability_get）由 cloud.rs 提供，仅允许 /api/v1/capability 前缀。
import { getVersion } from "@tauri-apps/api/app";
import { invoke } from "./tauri";

const BASE = "/api/v1/capability";

/** 客户端标识：写入 Centrifugo token 的 info claim，供管控端在线连接列表识别来源。 */
const CLIENT_NAME = "wall-harness-desk";
let cachedVersion = "";
async function clientVersion(): Promise<string> {
  if (!cachedVersion) {
    try {
      cachedVersion = await getVersion();
    } catch {
      cachedVersion = "unknown";
    }
  }
  return cachedVersion;
}

/**
 * 客户端运行上下文（Rust get_client_context 命令返回，字段为 camelCase）。
 * profile/workspace 运行时可变（切换后须上报最新值），因此不缓存，每次实时读取。
 */
interface ClientContext {
  ip: string;
  mac: string;
  profile: string;
  workspace: string;
  /** SSO 登录用户名（未登录为空）；访问条件 USER 维度上报。 */
  user: string;
  /** 用户租户；客户端暂无稳定来源，保留字段以便后续接入。 */
  tenant: string;
  /**
   * 本机稳定标识（MAC 优先、回退设备 ID，旧版 Rust 可能没有该字段）。
   * 通知中心按它路由「只发给这台机器」的消息，也是 Centrifugo 的 notices:c:<id> 频道名。
   */
  clientId: string;
}
async function clientContext(): Promise<ClientContext> {
  try {
    const ctx = await invoke<ClientContext>("get_client_context");
    // 兼容旧版 Rust 命令（尚无 user/tenant/clientId 字段）：用 ?? 兜底，避免展开覆盖重复键。
    return {
      ...ctx,
      user: ctx.user ?? "",
      tenant: ctx.tenant ?? "",
      clientId: ctx.clientId ?? "",
    };
  } catch {
    // 网卡枚举/状态读取失败不应阻断凭证领取；后端会忽略空值字段。
    return { ip: "", mac: "", profile: "", workspace: "", user: "", tenant: "", clientId: "" };
  }
}

/**
 * 访问条件的客户端上报参数（V24）。市场目录查询与下载共用，确保「查询可见」与
 * 「下载可用」使用同一份上下文。空值一并传入，后端忽略空维度。
 */
export async function clientAccessQuery(): Promise<[string, string][]> {
  const ctx = await clientContext();
  return [
    ["clientMac", ctx.mac],
    ["clientIp", ctx.ip],
    ["clientUser", ctx.user],
    ["clientTenant", ctx.tenant],
    ["clientWorkspace", ctx.workspace],
  ];
}

export type MarketType = "PLUGIN" | "SKILL" | "RECIPE";

export interface CatalogItem {
  id: number;
  capCode: string;
  name: string;
  description: string;
  capType: MarketType;
  version: string;
  author: string;
  downloadUrl: string;
  /**
   * 真正可安装的 pnpm 依赖规格（npm 包名 / git+URL#path:子目录）。
   * 与 capCode 严格区分：capCode 是能力标识，本身在 npm 上不存在。
   * 为空 = 该条目暂不可一键安装。
   */
  installSpec: string;
  installMethod: string;
  tags: string;
  cover: string;
  status: number;
  updateTime: string;
}

function toQuery(type?: MarketType): [string, string][] {
  const q: [string, string][] = [];
  if (type) q.push(["type", type]);
  return q;
}

/** 拉取上架市场目录（CatalogController.list 直接返回 CatalogVO[]）。带客户端上下文以按访问条件过滤。 */
export async function getMarketList(type?: MarketType): Promise<CatalogItem[]> {
  const access = await clientAccessQuery();
  return (await invoke("cloud_capability_get", {
    path: `${BASE}/catalog/list`,
    query: [...toQuery(type), ...access],
  })) as CatalogItem[];
}

/**
 * 领取 Centrifugo 订阅凭证（同样落在 cloud_capability_get 白名单内）。
 * enabled=false 表示服务端未配置中间通道，客户端只走启动 + 定时兜底。
 */
export interface CapabilityPushToken {
  enabled: boolean;
  url: string;
  token: string;
  channel: string;
  /** epoch 毫秒。 */
  expiresAt: number;
}

export async function getCapabilityPushToken(): Promise<CapabilityPushToken> {
  // 上报客户端名/版本/IP/MAC/profile/工作台/clientId：后端写入 JWT 的 info claim，Centrifugo 透传到 presence，
  // 管控端在线连接表即可显示「谁 + 哪台机器 + 哪个 profile/工作台」，便于精确管理；
  // clientId 另用于签发 notices:c:<clientId> 的订阅权（本机定向通知）。
  const [version, ctx] = await Promise.all([clientVersion(), clientContext()]);
  return (await invoke("cloud_capability_get", {
    path: `${BASE}/push/token`,
    query: [
      ["clientName", CLIENT_NAME],
      ["clientVersion", version],
      ["clientIp", ctx.ip],
      ["clientMac", ctx.mac],
      ["clientProfile", ctx.profile],
      ["clientWorkspace", ctx.workspace],
      ["clientId", ctx.clientId],
    ],
  })) as CapabilityPushToken;
}

/**
 * 云端配方广场条目（与后端 RecipeVO 对齐）。
 * 一个配方 = 建议 profile 名 + 插件规格 + 技能规格 + 中英双语文案，由管控端维护。
 */
export interface CloudRecipe {
  id: number;
  recipeCode: string;
  titleZh: string;
  titleEn: string;
  descZh: string;
  descEn: string;
  suggestedProfile: string;
  /** 插件安装规格（管控端按类型分开维护）。 */
  plugins?: string[];
  /** 技能安装规格（管控端按类型分开维护）。 */
  skills?: string[];
  sortOrder: number;
  status: number;
  updateTime?: string;
}

/** 拉取上架配方广场目录（仅 status=1，按 sort_order 升序）。 */
export async function getRecipes(): Promise<CloudRecipe[]> {
  return (await invoke("cloud_capability_get", {
    path: `${BASE}/recipe/list`,
    query: [],
  })) as CloudRecipe[];
}

/**
 * 云端工作台条目（与后端 WorkspaceVO 对齐）。
 *
 * 一个工作台 = 归属的 dsh profile + 启用的插件 id 白名单 + 可见技能集。
 * 工作台共享归属 profile 的 node_modules（依赖不重复安装，比 profile 更轻量），
 * 但启用插件、技能与会话存储相互隔离——隔离由客户端物化时写入的 cordis patch 层兑现。
 */
export interface CloudWorkspace {
  id: number;
  workspaceCode: string;
  /** 归属的 dsh profile 名。 */
  profileCode: string;
  titleZh: string;
  titleEn: string;
  descZh: string;
  descEn: string;
  /** 64x64 PNG base64（不含 data URL 前缀）；空表示未配置图标。 */
  iconBase64: string;
  /** 启用的 cordis 插件 id 白名单；空数组表示不裁剪（全量启用父 profile 插件）。 */
  pluginIds: string[];
  /** 该工作台可见的技能目录名；空数组表示沿用默认技能根。 */
  skills: string[];
  sortOrder: number;
  status: number;
  updateTime?: string;
}

/** 拉取上架工作台目录（仅 status=1，按 sort_order 升序）。 */
export async function getWorkspaces(): Promise<CloudWorkspace[]> {
  const list = await invoke("cloud_capability_get", {
    path: `${BASE}/workspace/list`,
    query: [],
  });
  // 后端异常时可能返回 null：这里兜底成空数组，避免调用方把 null 写进全局
  // state 后，读 .length / .map 的组件直接崩溃。
  return Array.isArray(list) ? (list as CloudWorkspace[]) : [];
}
