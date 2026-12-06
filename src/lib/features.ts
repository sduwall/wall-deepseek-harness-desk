// 欢迎页的功能目录。
//
// 早先欢迎页写死三张卡（配方广场 / 安全模式 / 多 Profile），既不全也不随版本变化；
// 现在改成「功能目录 + 实时状态」两份数据拼出来的页面：
//
//   * 目录（本文件）：产品当前全部功能，按使用场景分组，中英双语；
//   * 状态（组件里算）：运行时 / 对话 / profile / 工作台 / 账号 / 更新 / 安全模式 /
//     内存守护 / 通知，全部来自 store 与会话镜像的实时值。
//
// 这样新增功能只要在这里补一条，欢迎页自动带上；状态则永远反映这台机器的实际情况，
// 不会出现「功能早就变了，欢迎页还在讲老故事」。

export type CatalogLang = "zh" | "en";

/** 状态徽标：ok=可用/已就绪，warn=需要注意，idle=未启用/未检测。 */
export type StatusTone = "ok" | "warn" | "idle";

export interface LiveStatus {
  text: string;
  tone: StatusTone;
}

/** `statusId` 与组件里算出的状态表对应；没有 statusId 的条目只做功能介绍。 */
export interface FeatureItem {
  name: string;
  desc: string;
  statusId?: string;
}

export interface FeatureGroup {
  id: string;
  title: string;
  items: FeatureItem[];
}

const ZH: FeatureGroup[] = [
  {
    id: "chat",
    title: "对话与内核",
    items: [
      { name: "本地对话", desc: "会话直接跑在本机的 dsh 里，模型与工具不出本机。", statusId: "conversation" },
      { name: "多 Profile", desc: "多套 profile 并存，插件栈互不干扰，随时切换。", statusId: "profile" },
      { name: "安全模式", desc: "配置出错时以干净的 web 基线启动，先把界面救回来。", statusId: "safeMode" },
      { name: "工作目录自检", desc: "对话目录失效时给出候选路径并修复 workspace.json，会话 cwd 一并更新。" },
    ],
  },
  {
    id: "runtime",
    title: "运行时",
    items: [
      { name: "内置托管运行时", desc: "应用自带 Node 与 dsh，开箱即用，不用先装环境。", statusId: "runtime" },
      { name: "系统 / 自定义来源", desc: "也可以优先使用系统 PATH，或用 DSH_BIN 指定已有的 dsh。" },
      { name: "安装与升级", desc: "运行时可一键安装，但不会在后台静默替换你的版本。" },
    ],
  },
  {
    id: "plugins",
    title: "插件与技能",
    items: [
      { name: "插件中心", desc: "已装列表、市场目录、本地安装三合一，装完即可在对话里用。" },
      { name: "技能安装", desc: "从本地技能包安装与卸载，技能目录按工作台隔离。" },
      { name: "依赖共享", desc: "同一 profile 下的工作台共享 node_modules，不必重复安装。" },
    ],
  },
  {
    id: "workspace",
    title: "工作台",
    items: [
      { name: "云端工作台", desc: "按管控端目录启停工作台，插件与技能各用各的。", statusId: "workspace" },
      { name: "隔离层", desc: "白名单裁剪插件、重定向技能与会话目录；会话存储等基础设施恒定启用。" },
    ],
  },
  {
    id: "update",
    title: "更新与发布",
    items: [
      { name: "应用更新", desc: "Gitee / GitHub 双源，可配镜像；检查与安装都留在客户端里。", statusId: "update" },
      { name: "dsh 更新", desc: "与客户端分开检查，可自动安装，也可只提示。" },
      { name: "发布说明", desc: "设置页直接查看云端发布说明，不用跳外部网页。" },
    ],
  },
  {
    id: "feedback",
    title: "反馈与工单",
    items: [
      { name: "意见反馈", desc: "带附件与会话记录提交问题，省去来回描述环境。" },
      { name: "我的反馈", desc: "与维护者会话式跟进，历史记录都在面板里。" },
      { name: "版本修正工单", desc: "本机上报过的兼容性工单集中查看，误报可撤单。" },
    ],
  },
  {
    id: "observability",
    title: "能力与可观测",
    items: [
      { name: "能力清单", desc: "上报本机能力快照，在分析看板里看趋势与差异。" },
      { name: "数据开关", desc: "匿名遥测、会话上报、本地上报各自独立，随时关闭。" },
      { name: "Langfuse", desc: "可接入自建 Langfuse，查看会话轨迹与耗时。" },
    ],
  },
  {
    id: "account",
    title: "账号与云端",
    items: [
      { name: "OIDC 登录", desc: "账号态可提交反馈、同步配置、拉取云端目录。", statusId: "account" },
      { name: "访客模式", desc: "连不上管控端也能本地对话；云功能统一提示，不静默失败。" },
      { name: "同步与通知", desc: "配置跨设备同步，云端通知实时推送到本机通知中心。" },
    ],
  },
  {
    id: "system",
    title: "系统集成",
    items: [
      { name: "开机自启与托盘", desc: "登录后自动拉起 Harness，关窗退到托盘继续跑。" },
      { name: "通知中心", desc: "任务完成与需要交互时提醒，通知策略可调。", statusId: "notification" },
      { name: "内存守护", desc: "窗口失焦时卸载页面，长时间空闲自动回收，避免越用越占内存。", statusId: "memory" },
      { name: "主题 / 缩放 / 语言", desc: "跟随系统深浅色，界面缩放与语言都能改。" },
    ],
  },
  {
    id: "maintenance",
    title: "排查与迁移",
    items: [
      { name: "日志", desc: "启动日志与崩溃日志集中在设置页，一键打开目录。" },
      { name: "配置导出 / 导入", desc: "把 profile 配置与本机偏好打包，换机器接着用。" },
      { name: "自动备份", desc: "导入前自动备份到本机目录，配置改坏了可以回滚。" },
    ],
  },
];

const EN: FeatureGroup[] = [
  {
    id: "chat",
    title: "Chat & core",
    items: [
      { name: "Local chat", desc: "Sessions run in the dsh on this machine — models and tools stay local.", statusId: "conversation" },
      { name: "Profiles", desc: "Several profiles side by side, each with its own plugin stack.", statusId: "profile" },
      { name: "Safe mode", desc: "Boots from a clean web baseline when config breaks, so you can recover the UI first.", statusId: "safeMode" },
      { name: "Working-directory check", desc: "When a chat directory disappears, offers candidate paths and repairs workspace.json (session cwd included)." },
    ],
  },
  {
    id: "runtime",
    title: "Runtime",
    items: [
      { name: "Bundled runtime", desc: "Ships its own Node and dsh — no environment setup needed.", statusId: "runtime" },
      { name: "System / custom source", desc: "Prefer the system PATH, or point DSH_BIN at an existing dsh." },
      { name: "Install & upgrade", desc: "One-click runtime install, and it never silently swaps your version." },
    ],
  },
  {
    id: "plugins",
    title: "Plugins & skills",
    items: [
      { name: "Plugin center", desc: "Installed, marketplace and local install in one panel." },
      { name: "Skill install", desc: "Install and remove local skill packages; skill roots are per workspace." },
      { name: "Shared deps", desc: "Workspaces under one profile share node_modules instead of reinstalling." },
    ],
  },
  {
    id: "workspace",
    title: "Workspaces",
    items: [
      { name: "Cloud workspaces", desc: "Start and stop workspaces from the control-plane catalog.", statusId: "workspace" },
      { name: "Isolation layer", desc: "Whitelist-trims plugins and redirects skill/session roots; infrastructure entries stay on." },
    ],
  },
  {
    id: "update",
    title: "Updates & releases",
    items: [
      { name: "App updates", desc: "Gitee / GitHub dual source with optional mirror.", statusId: "update" },
      { name: "dsh updates", desc: "Checked separately from the app; install automatically or just be told." },
      { name: "Release notes", desc: "Read cloud release notes inside Settings, no external page needed." },
    ],
  },
  {
    id: "feedback",
    title: "Feedback & tickets",
    items: [
      { name: "Send feedback", desc: "Attach files and session logs instead of describing your environment." },
      { name: "My feedback", desc: "Follow up conversationally; the whole history stays in the panel." },
      { name: "Compat tickets", desc: "Every compatibility ticket this machine filed, with withdraw." },
    ],
  },
  {
    id: "observability",
    title: "Capabilities & observability",
    items: [
      { name: "Capability inventory", desc: "Snapshots of what this machine can do, with trend charts." },
      { name: "Data switches", desc: "Anonymous telemetry, session reporting and local-upload reporting are independent." },
      { name: "Langfuse", desc: "Hook up your own Langfuse to inspect session traces and timings." },
    ],
  },
  {
    id: "account",
    title: "Account & cloud",
    items: [
      { name: "OIDC login", desc: "Signed-in mode unlocks feedback, config sync and cloud catalogs.", statusId: "account" },
      { name: "Guest mode", desc: "Local chat still works without the control plane; cloud features say so instead of failing silently." },
      { name: "Sync & notices", desc: "Cross-device config sync and cloud notices pushed to the notification center." },
    ],
  },
  {
    id: "system",
    title: "System integration",
    items: [
      { name: "Launch at login & tray", desc: "Starts with the OS and keeps running in the tray after the window closes." },
      { name: "Notification center", desc: "Task completion and action-needed alerts, with per-type switches.", statusId: "notification" },
      { name: "Memory guard", desc: "Unloads the page when unfocused and recycles it when idle, so memory doesn't creep.", statusId: "memory" },
      { name: "Theme / zoom / language", desc: "Follows the system appearance; zoom and UI language are adjustable." },
    ],
  },
  {
    id: "maintenance",
    title: "Troubleshooting & migration",
    items: [
      { name: "Logs", desc: "Startup and crash logs in Settings, with a shortcut to the folder." },
      { name: "Export / import config", desc: "Pack profile config plus local preferences to move to another machine." },
      { name: "Auto backup", desc: "Backs up to a local folder before import, so a bad config can be rolled back." },
    ],
  },
];

export function buildFeatureCatalog(lang: CatalogLang): FeatureGroup[] {
  return lang === "en" ? EN : ZH;
}

/** 状态徽标的统一文案（未拿到数据时用 idle，避免把「还不知道」说成「不可用」）。 */
export function liveStatusText(status: LiveStatus): string {
  return status.text;
}