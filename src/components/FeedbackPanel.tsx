import { useCallback, useEffect, useRef, useState } from "react";
import { useHarness } from "../store";
import { usePageSize } from "../lib/usePageSizePolicy";
import { Pager } from "./Pager";

/**
 * 意见反馈面板：提交 → 我的反馈 → 聊天记录详情，形成双向闭环。
 *
 * 设计要点：
 * - 提交与管理端 FeedbackDialog 同口径：5 档星级、低分展开问题类型、500 字上限、
 *   联系方式选填、默认附带环境信息、fingerprint 一次弹窗生命周期内固定（幂等）。
 * - 环境信息用 Tauri 的 get_client_context（appId/clientId/版本/profile 等），
 *   不采集浏览器 UA（桌面壳里 UA 是 WebView，定位价值低）。
 * - 列表只展示自己提交的反馈（服务端按 OIDC sub 隔离），状态标签显示处理进度。
 * - 详情按时间正序渲染对话流：自己的消息在右，管理员回复在左，状态轨迹居中；
 *   「已处理」时仍可追评，服务端会自动重开为「处理中」。
 * - 所有请求走 Tauri 命令（Bearer 由 Rust 注入），前端不接触令牌。
 */

/** 问题类型（与后端 FeedbackIssueType 枚举一致） */
const ISSUE_OPTIONS = [
  { value: "CRASH", label: "崩溃闪退" },
  { value: "PERF_SLOW", label: "卡顿性能" },
  { value: "FUNCTION_ERROR", label: "功能异常" },
  { value: "DATA_ERROR", label: "数据错误" },
  { value: "UI_UX", label: "界面体验" },
  { value: "OTHER", label: "其他" },
] as const;

/** 反馈类型（常显单选，与后端 FeedbackType 一致） */
const FEEDBACK_TYPE_OPTIONS = [
  { value: "ISSUE", label: "问题反馈" },
  { value: "SUGGESTION", label: "功能建议" },
  { value: "EXPERIENCE", label: "体验优化" },
  { value: "OTHER", label: "其他" },
] as const;

/** 严重程度（选填单选，与后端 FeedbackSeverity 一致） */
const SEVERITY_OPTIONS = [
  { value: "MINOR", label: "轻微" },
  { value: "NORMAL", label: "一般" },
  { value: "MAJOR", label: "严重" },
  { value: "BLOCKER", label: "阻塞" },
] as const;

const MAX_ATTACHMENTS = 3;
const MAX_ATTACHMENT_BYTES = 5 * 1024 * 1024;

const RATING_LABELS: Record<number, string> = {
  1: "很糟糕", 2: "不满意", 3: "一般般", 4: "满意", 5: "超级赞",
};

const STATUS_LABELS: Record<string, string> = {
  PENDING: "待处理", PROCESSING: "处理中", DONE: "已处理",
};

type FeedbackAttachment = {
  id: number;
  fileName: string;
  contentType?: string;
  fileSize?: number;
  url: string;
};

const CONTENT_PLACEHOLDER = "错过您的建议，我们可能失去优化机会！";

type FeedbackReply = {
  id: number;
  feedbackId: number;
  senderType: "USER" | "ADMIN" | "SYSTEM";
  senderName?: string;
  content: string;
  mine: boolean;
  createTime?: string;
};

type FeedbackItem = {
  id: number;
  rating: number;
  ratingLabel?: string;
  content?: string;
  issueTypeLabels?: string;
  contact?: string;
  clientVersion?: string;
  source?: string;
  feedbackType?: string;
  feedbackTypeLabel?: string;
  severity?: string;
  severityLabel?: string;
  modulePath?: string;
  attachments?: FeedbackAttachment[];
  status?: string;
  statusLabel?: string;
  replyCount?: number;
  replies?: FeedbackReply[];
  createTime?: string;
  updateTime?: string;
};

type PageResult<T> = { list: T[]; total: number; page: number; size: number };

function generateFingerprint(): string {
  if (typeof crypto !== "undefined" && typeof crypto.randomUUID === "function") {
    return crypto.randomUUID();
  }
  return `fb-${Date.now()}-${Math.random().toString(16).slice(2)}`;
}

function formatTime(value?: string): string {
  if (!value) return "—";
  // 后端返回 "yyyy-MM-dd HH:mm:ss"，直接展示；ISO 串则本地化
  if (/^\d{4}-\d{2}-\d{2} \d{2}:\d{2}:\d{2}$/.test(value)) return value;
  const d = new Date(value);
  return Number.isNaN(d.getTime()) ? value : d.toLocaleString();
}

/** 星级评分（只读/可点），纯 SVG 不依赖图标库。 */
function Stars({ value, onChange, size = 22 }: {
  value: number; onChange?: (v: number) => void; size?: number;
}) {
  return (
    <div className="feedback-stars" role="radiogroup" aria-label="整体体验评分">
      {[1, 2, 3, 4, 5].map((n) => (
        <button
          key={n}
          type="button"
          role="radio"
          aria-checked={value === n}
          aria-label={`${n} 星 ${RATING_LABELS[n]}`}
          title={`${n} 星 ${RATING_LABELS[n]}`}
          disabled={!onChange}
          className={`feedback-star${n <= value ? " active" : ""}`}
          onClick={() => onChange?.(n)}
        >
          <svg viewBox="0 0 24 24" width={size} height={size} aria-hidden="true">
            <path d="M12 2.6l2.9 6 6.6.9-4.8 4.6 1.2 6.5L12 17.6 6.1 20.6l1.2-6.5L2.5 9.5l6.6-.9z" />
          </svg>
        </button>
      ))}
      {value > 0 ? <span className="feedback-star-label">{RATING_LABELS[value]}</span> : null}
    </div>
  );
}

export function FeedbackPanel() {
  const { state, t, call, closePanels, openFeedback } = useHarness();
  const [tab, setTab] = useState<"submit" | "mine">("submit");

  // 提交表单状态
  const [rating, setRating] = useState(0);
  const [content, setContent] = useState("");
  const [contact, setContact] = useState("");
  const [issueTypes, setIssueTypes] = useState<string[]>([]);
  const [feedbackType, setFeedbackType] = useState<string>("ISSUE");
  const [severity, setSeverity] = useState<string>("");
  const [modulePath, setModulePath] = useState("");
  const [uploading, setUploading] = useState(false);
  const [uploadError, setUploadError] = useState<string | null>(null);
  const [withEnv, setWithEnv] = useState(true);
  const [submitting, setSubmitting] = useState(false);
  const [fingerprint, setFingerprint] = useState(generateFingerprint);
  const [submitMsg, setSubmitMsg] = useState<string | null>(null);
  const [submitError, setSubmitError] = useState<string | null>(null);

  // 我的反馈
  const [items, setItems] = useState<FeedbackItem[]>([]);
  const [total, setTotal] = useState(0);
  const [listPage, setListPage] = useState(1);
  // 分页档位走客户端统一机制（与工单、能力面板同一套：管控端配置 + 本地兜底）。
  const { size: listSize, setSize: setListSize, policy: listPolicy } = usePageSize(state.feedbackOpen);
  const [loadingList, setLoadingList] = useState(false);
  const [listError, setListError] = useState<string | null>(null);
  // 待上传截图（提交成功后随反馈 ID 一起上传；File 对象不序列化）
  const [pickedFiles, setPickedFiles] = useState<File[]>([]);
  const [pickedPreviews, setPickedPreviews] = useState<string[]>([]);
  // 待上传截图的 Object URL 句柄：重选/移除/提交/卸载都要回收，避免内存泄漏
  const pickedUrlsRef = useRef<string[]>([]);
  const fileInputRef = useRef<HTMLInputElement | null>(null);

  const [detail, setDetail] = useState<FeedbackItem | null>(null);
  const [detailLoading, setDetailLoading] = useState(false);
  // 附件预览图（key=attachmentId, value=Blob URL）
  const [shotCache, setShotCache] = useState<Record<number, string>>({});
  // 当前持有的 Blob URL，切换详情/卸载时统一 revoke，避免内存泄漏
  const shotUrlsRef = useRef<string[]>([]);
  // 放大的截图预览（应用内灯箱）
  const [shotPreview, setShotPreview] = useState<{ url: string; name: string } | null>(null);
  const [followup, setFollowup] = useState("");
  const [sendingFollowup, setSendingFollowup] = useState(false);

  const callRef = useRef(call);
  callRef.current = call;

  /** 只负责回收待上传截图的 Object URL，状态由调用方按场景重置。 */
  function revokePickedPreviews(): void {
    pickedUrlsRef.current.forEach((url) => URL.revokeObjectURL(url));
    pickedUrlsRef.current = [];
  }

  /** 退出详情：同时释放大图/缩略图 URL，避免灯箱停留在已回收的旧图上。 */
  function resetDetail(): void {
    shotUrlsRef.current.forEach((url) => URL.revokeObjectURL(url));
    shotUrlsRef.current = [];
    setShotCache({});
    setShotPreview(null);
    setDetail(null);
    setFollowup("");
  }

  // 分页参数放进 ref，避免 refreshList 依赖 page/size 后每次翻页都重建、
  // 连带触发「打开面板」那个 effect 把提交表单重置掉。
  const listQueryRef = useRef({ page: 1, size: listSize });
  listQueryRef.current = { page: listPage, size: listSize };
  const listSeqRef = useRef(0);

  const refreshList = useCallback(async (targetPage?: number) => {
    const page = Math.max(1, targetPage ?? listQueryRef.current.page);
    // 请求序号：面板刚打开时旧页请求可能还在路上，只认最后一次的结果。
    const seq = ++listSeqRef.current;
    setLoadingList(true);
    setListError(null);
    try {
      const res = (await callRef.current("feedback_list", {
        page,
        size: listQueryRef.current.size,
      })) as PageResult<FeedbackItem>;
      if (seq !== listSeqRef.current) return;
      const list = res?.list ?? [];
      const count = Number(res?.total ?? 0);
      // 提交/翻页后当前页可能被抽空：自动回退一页，不把用户留在空白页。
      if (list.length === 0 && count > 0 && page > 1) {
        setTotal(count);
        setListPage(page - 1);
        return;
      }
      setItems(list);
      setTotal(count);
    } catch (e) {
      if (seq !== listSeqRef.current) return;
      setListError(String(e));
    } finally {
      if (seq === listSeqRef.current) setLoadingList(false);
    }
  }, []);

  // 卸载时释放所有 Blob URL（详情大图 + 待上传截图），避免内存泄漏
  useEffect(
    () => () => {
      shotUrlsRef.current.forEach((url) => URL.revokeObjectURL(url));
      shotUrlsRef.current = [];
      pickedUrlsRef.current.forEach((url) => URL.revokeObjectURL(url));
      pickedUrlsRef.current = [];
    },
    [],
  );

  // 每次打开面板重置提交表单（fingerprint 新生成），并刷新列表；关闭时清理详情与预览
  useEffect(() => {
    if (!state.feedbackOpen) {
      resetDetail();
      revokePickedPreviews();
      setPickedFiles([]);
      setPickedPreviews([]);
      return;
    }
    setRating(0);
    setContent("");
    setContact("");
    setIssueTypes([]);
    setFeedbackType("ISSUE");
    setSeverity("");
    setModulePath("");
    revokePickedPreviews();
    setPickedFiles([]);
    setPickedPreviews([]);
    setUploadError(null);
    setWithEnv(true);
    setFingerprint(generateFingerprint());
    setSubmitMsg(null);
    setSubmitError(null);
    // 每次打开都从第 1 页看起
    setListPage(1);
  }, [state.feedbackOpen]);

  // 打开面板或翻页/改档位时拉当前页（表单重置只在上面的 effect 里做一次）。
  useEffect(() => {
    if (!state.feedbackOpen) return;
    void refreshList(listPage);
  }, [state.feedbackOpen, listPage, listSize, refreshList]);

  // 灯箱打开时按 Esc 关闭
  useEffect(() => {
    if (!shotPreview) return;
    const onKey = (e: KeyboardEvent) => {
      if (e.key === "Escape") setShotPreview(null);
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [shotPreview]);

  const lowScore = rating > 0 && rating <= 2;

  async function collectEnvInfo(): Promise<string | undefined> {
    if (!withEnv) return undefined;
    try {
      const ctx = (await callRef.current("get_client_context")) as Record<string, unknown>;
      return JSON.stringify({
        appId: ctx.appId,
        clientId: ctx.clientId,
        deviceId: ctx.deviceId,
        clientVersion: ctx.version ?? ctx.clientVersion,
        profile: state.activeProfile,
        os: ctx.os,
        arch: ctx.arch,
        lang: state.lang,
        ts: new Date().toISOString(),
      });
    } catch {
      // 环境信息采集失败不阻断提交
      return undefined;
    }
  }

  /** 选择截图：最多 3 张、单张≤5MB，生成前端预览 URL。 */
  function onPickFiles(event: React.ChangeEvent<HTMLInputElement>): void {
    setUploadError(null);
    const selected = Array.from(event.target.files ?? []);
    event.target.value = ""; // 允许再次选择同一文件
    if (selected.length === 0) return;
    const merged = [...pickedFiles, ...selected];
    if (merged.length > MAX_ATTACHMENTS) {
      setUploadError(`最多上传 ${MAX_ATTACHMENTS} 张截图`);
      return;
    }
    const oversized = merged.find((f) => f.size > MAX_ATTACHMENT_BYTES);
    if (oversized) {
      setUploadError(`「${oversized.name}」超过 5MB`);
      return;
    }
    // 重选时先回收旧 URL，否则每次追加都会泄漏一批 Blob
    revokePickedPreviews();
    setPickedFiles(merged);
    const urls = merged.map((f) => URL.createObjectURL(f));
    pickedUrlsRef.current = urls;
    setPickedPreviews(urls);
  }

  function removePicked(index: number): void {
    const url = pickedUrlsRef.current[index];
    if (url) URL.revokeObjectURL(url);
    pickedUrlsRef.current = pickedUrlsRef.current.filter((_, i) => i !== index);
    setPickedFiles((prev) => prev.filter((_, i) => i !== index));
    setPickedPreviews((prev) => prev.filter((_, i) => i !== index));
  }

  /** File → base64 正文（去掉 data URL 前缀）。 */
  function readAsBase64(file: File): Promise<string> {
    return new Promise((resolve, reject) => {
      const reader = new FileReader();
      reader.onload = () => {
        const result = String(reader.result ?? "");
        const comma = result.indexOf(",");
        resolve(comma >= 0 ? result.slice(comma + 1) : result);
      };
      reader.onerror = () => reject(new Error("读取图片失败"));
      reader.readAsDataURL(file);
    });
  }

  /**
   * base64 图片正文 → Blob URL。
   *
   * <p>用 Blob URL 而非 data URL：Chrome 会拦截顶层导航到 data: URL，
   * 点击缩略图在新标签页打开大图会失败；Blob URL 无此限制。
   */
  function base64ToObjectUrl(mime: string, base64: string): string {
    const binary = atob(base64);
    const bytes = new Uint8Array(binary.length);
    for (let i = 0; i < binary.length; i += 1) {
      bytes[i] = binary.charCodeAt(i);
    }
    return URL.createObjectURL(new Blob([bytes], { type: mime }));
  }

  async function onSubmit(): Promise<void> {
    if (rating === 0) {
      setSubmitError("请先为本次体验打分");
      return;
    }
    setSubmitting(true);
    setSubmitError(null);
    setSubmitMsg(null);
    setUploadError(null);
    try {
      const payload: Record<string, unknown> = {
        rating,
        content: content.trim() || undefined,
        issueTypes: issueTypes.length > 0 ? issueTypes : undefined,
        feedbackType,
        severity: severity || undefined,
        modulePath: modulePath.trim() || undefined,
        contact: contact.trim() || undefined,
        source: "CLIENT",
        envInfo: await collectEnvInfo(),
        fingerprint,
      };
      const res = (await callRef.current("feedback_submit", { payload })) as { id: number; duplicated: boolean };
      // 截图：提交成功后逐张上传（服务端要求先有 feedbackId 才能归属）
      let uploaded = 0;
      if (!res?.duplicated && pickedFiles.length > 0) {
        setUploading(true);
        for (const file of pickedFiles) {
          try {
            const base64Data = await readAsBase64(file);
            await callRef.current("feedback_upload_attachment", {
              feedbackId: res.id,
              fileName: file.name,
              mime: file.type || "image/png",
              base64Data,
            });
            uploaded += 1;
          } catch (e) {
            setUploadError(`「${file.name}」上传失败：${String(e)}`);
          }
        }
        setUploading(false);
      }
      const suffix = uploaded > 0 ? `（已附 ${uploaded} 张截图）` : "";
      setSubmitMsg(res?.duplicated ? "该反馈已提交，感谢支持" : `感谢反馈，我们会认真对待每一条建议${suffix}`);
      setRating(0);
      setContent("");
      setContact("");
      setIssueTypes([]);
      setFeedbackType("ISSUE");
      setSeverity("");
      setModulePath("");
      revokePickedPreviews();
      setPickedFiles([]);
      setPickedPreviews([]);
      setFingerprint(generateFingerprint());
      // 新提交的排在最前：回第 1 页再看
      setListPage(1);
      await refreshList(1);
    } catch (e) {
      setSubmitError(String(e));
    } finally {
      setSubmitting(false);
      setUploading(false);
    }
  }

  async function onOpenDetail(id: number): Promise<void> {
    // 切换详情前先清掉上一条的对话、灯箱与 Blob URL，避免旧图残留或灯箱指向已回收地址
    resetDetail();
    setDetailLoading(true);
    try {
      const res = (await callRef.current("feedback_detail", { id })) as FeedbackItem;
      setDetail(res);
      setFollowup("");
      // 逐张下载附件供 <img> 预览（下载失败不阻断详情展示）
      const cache: Record<number, string> = {};
      for (const att of res?.attachments ?? []) {
        try {
          const payload = (await callRef.current("feedback_download_attachment", {
            attachmentId: att.id,
          })) as { mime?: string; base64?: string };
          if (payload?.base64) {
            const objectUrl = base64ToObjectUrl(payload.mime || "image/png", payload.base64);
            shotUrlsRef.current.push(objectUrl);
            cache[att.id] = objectUrl;
          }
        } catch {
          // 单张图片预览失败不影响其它
        }
      }
      setShotCache(cache);
    } catch (e) {
      // 错误发生在「我的反馈」页，写 submitError 用户看不到
      setListError(String(e));
      setTab("mine");
    } finally {
      setDetailLoading(false);
    }
  }

  async function onSendFollowup(): Promise<void> {
    if (!detail || !followup.trim()) return;
    setSendingFollowup(true);
    try {
      await callRef.current("feedback_followup", { id: detail.id, content: followup.trim() });
      setFollowup("");
      const res = (await callRef.current("feedback_detail", { id: detail.id })) as FeedbackItem;
      setDetail(res);
      await refreshList();
    } catch (e) {
      setSubmitError(String(e));
    } finally {
      setSendingFollowup(false);
    }
  }

  function toggleIssue(value: string): void {
    setIssueTypes((prev) => prev.includes(value) ? prev.filter((v) => v !== value) : [...prev, value]);
  }

  if (!state.feedbackOpen) return null;

  return (
    <section className="panel feedback-panel" id="feedback-panel" aria-label="意见反馈">
      <div className="panel-heading">
        <div>
          <span className="panel-kicker">FEEDBACK</span>
          <h2>{t("feedback.title")}</h2>
        </div>
        <div className="panel-actions">
          <button className="icon-button" id="close-feedback-button" title={t("settings.closeTitle")} onClick={closePanels}>
            ×
          </button>
        </div>
      </div>

      <div className="feedback-tabs" role="tablist">
        <button type="button" role="tab" aria-selected={tab === "submit"}
          className={`feedback-tab${tab === "submit" ? " active" : ""}`}
          onClick={() => setTab("submit")}>
          {t("feedback.tab.submit")}
        </button>
        <button type="button" role="tab" aria-selected={tab === "mine"}
          className={`feedback-tab${tab === "mine" ? " active" : ""}`}
          onClick={() => { setTab("mine"); void refreshList(); }}>
          {t("feedback.tab.mine")}{total > 0 ? ` (${total})` : ""}
        </button>
      </div>

      <div className="feedback-content">
        {tab === "submit" ? (
          <div className="feedback-form">
            <p className="feedback-tip">{t("feedback.tip")}</p>

            <div className="feedback-field">
              <div className="feedback-label">{t("feedback.rating")}<span className="required">*</span></div>
              <Stars value={rating} onChange={setRating} />
            </div>

            {lowScore ? (
              <div className="feedback-field issue-field">
                <div className="feedback-label">{t("feedback.issueTitle")}<span className="optional">（{t("feedback.optional")}）</span></div>
                <div className="feedback-issue-grid">
                  {ISSUE_OPTIONS.map((o) => (
                    <label key={o.value} className={`feedback-issue-chip${issueTypes.includes(o.value) ? " active" : ""}`}>
                      <input type="checkbox" checked={issueTypes.includes(o.value)} onChange={() => toggleIssue(o.value)} />
                      {o.label}
                    </label>
                  ))}
                </div>
              </div>
            ) : null}

            <div className="feedback-field">
              <div className="feedback-label">{t("feedback.type")}<span className="required">*</span></div>
              <div className="feedback-type-grid">
                {FEEDBACK_TYPE_OPTIONS.map((o) => (
                  <label key={o.value}
                    className={`feedback-issue-chip${feedbackType === o.value ? " active" : ""}`}>
                    <input type="radio" name="feedback-type" checked={feedbackType === o.value}
                      onChange={() => setFeedbackType(o.value)} />
                    {o.label}
                  </label>
                ))}
              </div>
            </div>

            <div className="feedback-field">
              <div className="feedback-label">{t("feedback.severity")}<span className="optional">（{t("feedback.optional")}）</span></div>
              <div className="feedback-type-grid">
                {SEVERITY_OPTIONS.map((o) => (
                  <label key={o.value}
                    className={`feedback-issue-chip${severity === o.value ? " active" : ""}`}>
                    <input type="radio" name="feedback-severity" checked={severity === o.value}
                      onChange={() => setSeverity(o.value)} />
                    {o.label}
                  </label>
                ))}
              </div>
            </div>

            <div className="feedback-field">
              <div className="feedback-label">{t("feedback.module")}<span className="optional">（{t("feedback.optional")}）</span></div>
              <input type="text" className="feedback-input" maxLength={128} value={modulePath}
                placeholder={t("feedback.modulePlaceholder")} onChange={(e) => setModulePath(e.target.value)} />
            </div>

            <div className="feedback-field">
              <div className="feedback-label">{t("feedback.content")}<span className="optional">（{t("feedback.optional")}）</span></div>
              <textarea className="feedback-textarea" rows={5} maxLength={500} value={content}
                placeholder={CONTENT_PLACEHOLDER} onChange={(e) => setContent(e.target.value)} />
              <small className="feedback-counter">{content.length}/500</small>
            </div>

            <div className="feedback-field">
              <div className="feedback-label">{t("feedback.screenshots")}<span className="optional">（{t("feedback.optional")}，≤3 张 / 5MB）</span></div>
              <div className="feedback-shot-grid">
                {pickedPreviews.map((src, i) => (
                  <div className="feedback-shot" key={src}>
                    <img src={src} alt={pickedFiles[i]?.name ?? ""} />
                    <button type="button" className="feedback-shot-remove" title="移除"
                      onClick={() => removePicked(i)}>×</button>
                  </div>
                ))}
                {pickedFiles.length < MAX_ATTACHMENTS ? (
                  <button type="button" className="feedback-shot-add" onClick={() => fileInputRef.current?.click()}>
                    +
                  </button>
                ) : null}
              </div>
              <input ref={fileInputRef} type="file" accept="image/png,image/jpeg,image/gif,image/webp,image/bmp"
                multiple style={{ display: "none" }} onChange={onPickFiles} />
            </div>

            <div className="feedback-field">
              <div className="feedback-label">{t("feedback.contact")}<span className="optional">（{t("feedback.optional")}）</span></div>
              <input type="text" className="feedback-input" maxLength={64} value={contact}
                placeholder="邮箱 / 手机号 / 工号" onChange={(e) => setContact(e.target.value)} />
            </div>

            <label className="feedback-env-check">
              <input type="checkbox" checked={withEnv} onChange={(e) => setWithEnv(e.target.checked)} />
              {t("feedback.envHint")}
            </label>

            {submitError ? <p className="feedback-error" role="alert">{submitError}</p> : null}
            {uploadError ? <p className="feedback-error" role="alert">{uploadError}</p> : null}
            {submitMsg ? <p className="feedback-success" role="status">{submitMsg}</p> : null}

            <div className="feedback-actions">
              <button type="button" className="primary-button" id="feedback-submit-button"
                disabled={submitting || uploading || rating === 0} onClick={() => void onSubmit()}>
                {uploading ? t("feedback.uploadingShots") : submitting ? t("feedback.submitting") : t("feedback.submit")}
              </button>
              <button type="button" className="toolbar-button" onClick={() => { setTab("mine"); void refreshList(); }}>
                {t("feedback.viewMine")}
              </button>
            </div>
          </div>
        ) : detail ? (
          <div className="feedback-detail">
            <button type="button" className="toolbar-button feedback-back" onClick={resetDetail}>
              ← {t("feedback.backToList")}
            </button>
            <div className="feedback-detail-head">
              <Stars value={detail.rating} size={16} />
              <span className={`feedback-status status-${detail.status || "PENDING"}`}>
                {detail.statusLabel || STATUS_LABELS[detail.status || ""] || detail.status}
              </span>
              <small>{formatTime(detail.createTime)}</small>
            </div>
            <div className="feedback-detail-meta">
              {detail.feedbackTypeLabel ? <span className="feedback-meta-chip">{detail.feedbackTypeLabel}</span> : null}
              {detail.severityLabel ? <span className="feedback-meta-chip">{detail.severityLabel}</span> : null}
              {detail.modulePath ? <span className="feedback-meta-chip">{detail.modulePath}</span> : null}
            </div>
            {detailLoading ? <p className="feedback-tip">{t("common.checking")}</p> : null}

            {detail.attachments && detail.attachments.length > 0 ? (
              <div className="feedback-detail-shots">
                {detail.attachments.map((att) => (
                  // 用 button 而非外链：Tauri WebView 默认阻止新窗口导航，
                  // 外链打不开；Blob URL 也无法交给系统程序打开，故在应用内做灯箱预览。
                  <button key={att.id} type="button" className="feedback-detail-shot"
                    onClick={() => {
                      const url = shotCache[att.id];
                      if (url) setShotPreview({ url, name: att.fileName });
                    }}
                    title={att.fileName}>
                    {shotCache[att.id]
                      ? <img src={shotCache[att.id]} alt={att.fileName} />
                      : <span className="feedback-shot-loading">图片加载中…</span>}
                  </button>
                ))}
              </div>
            ) : null}

            {/* 截图放大预览（应用内灯箱）：点击缩略图打开，点遮罩或按 Esc 关闭 */}
            {shotPreview ? (
              <div className="feedback-shot-lightbox" role="dialog" aria-modal="true"
                aria-label={shotPreview.name}
                onClick={() => setShotPreview(null)}>
                <img className="feedback-shot-lightbox-img" src={shotPreview.url} alt={shotPreview.name}
                  onClick={(e) => e.stopPropagation()} />
                <button type="button" className="feedback-shot-lightbox-close"
                  onClick={() => setShotPreview(null)}
                  aria-label={t("feedback.shotClose")}>
                  ×
                </button>
                <span className="feedback-shot-lightbox-name">{shotPreview.name}</span>
              </div>
            ) : null}

            <div className="feedback-chat">
              {detail.replies?.map((row) => (
                <div key={row.id} className={`chat-row chat-${row.senderType}${row.mine ? " mine" : ""}`}>
                  {row.senderType !== "SYSTEM" ? (
                    <span className="chat-avatar" aria-hidden="true">
                      {row.senderType === "ADMIN" ? "管" : "我"}
                    </span>
                  ) : null}
                  <div className="chat-bubble">
                    <div className="chat-meta">
                      <strong>{row.senderType === "SYSTEM"
                        ? t("feedback.system")
                        : row.senderType === "ADMIN" ? (row.senderName || t("feedback.admin")) : t("feedback.me")}</strong>
                      <span>{formatTime(row.createTime)}</span>
                    </div>
                    <pre className="chat-content">{row.content}</pre>
                  </div>
                </div>
              ))}
            </div>

            <div className="feedback-followup">
              <textarea className="feedback-textarea" rows={3} maxLength={500} value={followup}
                placeholder={t("feedback.followupPlaceholder")}
                onChange={(e) => setFollowup(e.target.value)} />
              <div className="feedback-actions">
                <button type="button" className="primary-button" id="feedback-followup-button"
                  disabled={sendingFollowup || !followup.trim()} onClick={() => void onSendFollowup()}>
                  {sendingFollowup ? t("feedback.sending") : t("feedback.sendFollowup")}
                </button>
                <small className="feedback-hint">{t("feedback.reopenHint")}</small>
              </div>
            </div>
          </div>
        ) : (
          <div className="feedback-mine">
            {listError ? <p className="feedback-error" role="alert">{listError}</p> : null}
            {loadingList ? (
              <p className="feedback-tip">{t("common.checking")}</p>
            ) : items.length === 0 ? (
              <div className="feedback-empty">
                <p>{t("feedback.empty")}</p>
                <button type="button" className="toolbar-button" onClick={() => setTab("submit")}>
                  {t("feedback.tab.submit")}
                </button>
              </div>
            ) : (
              <ul className="feedback-list">
                {items.map((item) => (
                  <li key={item.id} className="feedback-list-item">
                    <button type="button" className="feedback-list-main" onClick={() => void onOpenDetail(item.id)}>
                      <div className="feedback-list-row">
                        <Stars value={item.rating} size={14} />
                        <span className={`feedback-status status-${item.status || "PENDING"}`}>
                          {item.statusLabel || STATUS_LABELS[item.status || ""] || item.status}
                        </span>
                        {(item.replyCount ?? 0) > 0 ? (
                          <span className="feedback-reply-badge">{item.replyCount} {t("feedback.replies")}</span>
                        ) : null}
                      </div>
                      <p className="feedback-list-content">{item.content || t("feedback.noContent")}</p>
                      <small className="feedback-list-meta">
                        {formatTime(item.createTime)}
                        {item.issueTypeLabels ? ` · ${item.issueTypeLabels}` : ""}
                        {item.clientVersion ? ` · v${item.clientVersion}` : ""}
                      </small>
                    </button>
                  </li>
                ))}
              </ul>
            )}
            <Pager
              idPrefix="feedback"
              page={listPage}
              size={listSize}
              total={total}
              policy={listPolicy}
              disabled={loadingList || items.length === 0}
              onPageChange={setListPage}
              onSizeChange={(next) => {
                setListSize(next);
                setListPage(1);
              }}
            />
          </div>
        )}
      </div>
    </section>
  );
}
