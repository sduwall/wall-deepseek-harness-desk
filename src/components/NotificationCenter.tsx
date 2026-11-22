import { useEffect, useState, type MouseEvent } from "react";
import { useHarness } from "../store";
import type { AppNotification, NotificationCategory } from "../types";

/**
 * 通知中心：右上角铃铛 + 未读徽标，点开查看历史通知与详情。
 *
 * 与一次性 Toast 的区别：Toast 3.8 秒后消失，这里把每条 Toast / 系统通知
 * 都记入可持久化历史，未读计数常驻，用户可逐条展开看结构化详情、标记已读
 * 或清空。所有数据来自 store 的 notifications（localStorage 持久化）。
 */

const CATEGORY_META: Record<NotificationCategory, { glyph: string; labelKey: string }> = {
  catalog: { glyph: "⇩", labelKey: "notification.cat.catalog" },
  harness: { glyph: "▶", labelKey: "notification.cat.harness" },
  update: { glyph: "⟳", labelKey: "notification.cat.update" },
  plugin: { glyph: "⊞", labelKey: "notification.cat.plugin" },
  system: { glyph: "◉", labelKey: "notification.cat.system" },
  info: { glyph: "i", labelKey: "notification.cat.info" },
  error: { glyph: "!", labelKey: "notification.cat.error" },
};

function relativeTime(timestamp: number, t: (k: string, v?: Record<string, string | number>) => string): string {
  const diff = Math.max(0, Date.now() - timestamp);
  if (diff < 60_000) return t("notification.justNow");
  if (diff < 3_600_000) return t("notification.minutesAgo", { n: Math.floor(diff / 60_000) });
  if (diff < 86_400_000) return t("notification.hoursAgo", { n: Math.floor(diff / 3_600_000) });
  return t("notification.daysAgo", { n: Math.floor(diff / 86_400_000) });
}

function NotificationItem({
  item,
  expanded,
  onToggle,
}: {
  item: AppNotification;
  expanded: boolean;
  onToggle: () => void;
}) {
  const { t } = useHarness();
  const meta = CATEGORY_META[item.category] ?? CATEGORY_META.info;
  const hasDetail = !!item.detail && Object.keys(item.detail).length > 0;

  return (
    <li className={`notification-item${item.read ? "" : " unread"}${expanded ? " expanded" : ""}`}>
      <button type="button" className="notification-item-main" onClick={onToggle}>
        <span className={`notification-item-icon cat-${item.category}`} aria-hidden="true">
          {meta.glyph}
        </span>
        <span className="notification-item-content">
          <span className="notification-item-topline">
            <strong className="notification-item-title">{item.title}</strong>
            <time className="notification-item-time" dateTime={new Date(item.timestamp).toISOString()}>
              {relativeTime(item.timestamp, t)}
            </time>
          </span>
          <span className="notification-item-body">{item.body}</span>
          <span className="notification-item-foot">
            <span className="notification-item-cat">{t(meta.labelKey)}</span>
            {hasDetail ? <span className="notification-item-more">{t("notification.viewDetail")}</span> : null}
          </span>
        </span>
        {!item.read ? <span className="notification-dot" aria-label={t("notification.unreadLabel")} /> : null}
      </button>
      {expanded ? (
        <div className="notification-item-detail">
          {hasDetail ? (
            <dl className="notification-detail-grid">
              {Object.entries(item.detail ?? {}).map(([key, value]) => (
                <div className="notification-detail-row" key={key}>
                  <dt>{key}</dt>
                  <dd>{value}</dd>
                </div>
              ))}
            </dl>
          ) : null}
          <div className="notification-detail-exact">
            {t("notification.field.time")}: {new Date(item.timestamp).toLocaleString()}
          </div>
        </div>
      ) : null}
    </li>
  );
}

export function NotificationCenter() {
  const {
    t,
    state,
    markNotificationRead,
    markAllNotificationsRead,
    clearNotifications,
    openNotificationCenter,
    closeNotificationCenter,
  } = useHarness();
  const [tab, setTab] = useState<"all" | "unread">("all");
  const [expandedId, setExpandedId] = useState<string | null>(null);
  const [confirmClear, setConfirmClear] = useState(false);

  const open = state.notificationCenterOpen;
  const notifications = state.notifications;
  const unreadCount = notifications.filter((n) => !n.read).length;
  const visible = tab === "unread" ? notifications.filter((n) => !n.read) : notifications;

  function toggleOpen(): void {
    if (open) closeNotificationCenter();
    else openNotificationCenter();
  }

  function handleItemClick(item: AppNotification): void {
    if (!item.read) markNotificationRead(item.id);
    setExpandedId((prev) => (prev === item.id ? null : item.id));
  }

  // 点击面板内通知项以外的任何地方（标题栏 / tab / 空白 / 底部操作区）都折叠
  // 已展开的详情，符合「点开详情、点别处收起」的直觉；点通知项本身由
  // handleItemClick 处理，这里通过 closest 排除，避免点开/收起互相抵消。
  function handlePopoverClick(event: MouseEvent<HTMLDivElement>): void {
    const target = event.target as HTMLElement | null;
    if (target?.closest(".notification-item")) return;
    setExpandedId(null);
    setConfirmClear(false);
  }

  // 面板关闭（点铃铛 / 遮罩 / ×）后清空展开态与确认态，下次打开是干净状态。
  useEffect(() => {
    if (!open) {
      setExpandedId(null);
      setConfirmClear(false);
    }
  }, [open]);

  return (
    <>
      {open ? <div className="notification-backdrop" onClick={closeNotificationCenter} /> : null}
      <div className="notification-center">
        <button
          type="button"
          className="notification-trigger"
          id="notification-trigger"
          aria-haspopup="dialog"
          aria-expanded={open}
          title={t("notification.center")}
          onClick={toggleOpen}
        >
          <svg viewBox="0 0 20 20" aria-hidden="true" focusable="false" className="notification-bell">
            <path d="M10 2.5a4.5 4.5 0 0 0-4.5 4.5v2.6c0 .6-.22 1.15-.62 1.57L3.7 12.2c-.6.6-.18 1.63.7 1.63h11.2c.88 0 1.3-1.03.7-1.63l-1.18-1.13a2.22 2.22 0 0 1-.62-1.57V7A4.5 4.5 0 0 0 10 2.5Z" />
            <path d="M8.2 16.1a1.9 1.9 0 0 0 3.6 0" fill="none" stroke="currentColor" strokeWidth="1.4" strokeLinecap="round" />
          </svg>
          {unreadCount > 0 ? (
            <span className="notification-badge" aria-label={t("notification.unreadBadge", { count: unreadCount })}>
              {unreadCount > 9 ? "9+" : unreadCount}
            </span>
          ) : null}
        </button>

        {open ? (
          <div className="notification-popover" role="dialog" aria-label={t("notification.center")} onClick={handlePopoverClick}>
            <div className="notification-head">
              <div className="notification-head-title">
                <strong>{t("notification.center")}</strong>
                {unreadCount > 0 ? <span className="notification-head-count">{t("notification.unreadBadge", { count: unreadCount })}</span> : null}
              </div>
              <div className="notification-head-actions">
                {unreadCount > 0 ? (
                  <button type="button" className="notification-text-button" onClick={markAllNotificationsRead}>
                    {t("notification.markAllRead")}
                  </button>
                ) : null}
                <button type="button" className="icon-button notification-close" onClick={closeNotificationCenter} title={t("common.close")}>
                  ×
                </button>
              </div>
            </div>

            <div className="notification-tabs" role="tablist">
              <button
                type="button"
                role="tab"
                aria-selected={tab === "all"}
                className={tab === "all" ? "active" : ""}
                onClick={() => setTab("all")}
              >
                {t("notification.all")}
              </button>
              <button
                type="button"
                role="tab"
                aria-selected={tab === "unread"}
                className={tab === "unread" ? "active" : ""}
                onClick={() => setTab("unread")}
              >
                {t("notification.unread")}
                {unreadCount > 0 ? <span className="notification-tab-count">{unreadCount}</span> : null}
              </button>
            </div>

            <div className="notification-list">
              {visible.length === 0 ? (
                <div className="notification-empty">
                  {tab === "unread" ? t("notification.emptyUnread") : t("notification.empty")}
                </div>
              ) : (
                <ul>
                  {visible.map((item) => (
                    <NotificationItem
                      key={item.id}
                      item={item}
                      expanded={expandedId === item.id}
                      onToggle={() => handleItemClick(item)}
                    />
                  ))}
                </ul>
              )}
            </div>

            {notifications.length > 0 ? (
              <div className="notification-foot">
                {confirmClear ? (
                  <>
                    <span className="notification-clear-hint">{t("notification.clearConfirm")}</span>
                    <button
                      type="button"
                      className="notification-text-button danger"
                      onClick={() => {
                        clearNotifications();
                        setExpandedId(null);
                        setConfirmClear(false);
                      }}
                    >
                      {t("notification.clearConfirmYes")}
                    </button>
                    <button type="button" className="notification-text-button" onClick={() => setConfirmClear(false)}>
                      {t("common.cancel")}
                    </button>
                  </>
                ) : (
                  <button type="button" className="notification-text-button" onClick={() => setConfirmClear(true)}>
                    {t("notification.clear")}
                  </button>
                )}
              </div>
            ) : null}
          </div>
        ) : null}
      </div>
    </>
  );
}
