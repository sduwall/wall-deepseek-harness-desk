import { useEffect } from "react";
import { applyAccountMenuGuard } from "../lib/accountMenuGuard";

/**
 * 无 UI 守卫组件：隐藏 dsh iframe 内账号菜单的「意见反馈 / 登录 / 退出登录」。
 *
 * 账号 launcher 及其弹出菜单都由 dsh 前端插件在 iframe 里渲染，桌面壳 React 树拿不到
 * 它的状态。这里沿用 WorkspaceSwitchChip 的同源 DOM 读取方式：拿到 `#harness-frame` 的
 * contentDocument，在 iframe 加载完成后应用隐藏规则，并用 MutationObserver 监听 body
 * 的 DOM 变化——dsh 重渲染（重新打开账号菜单、切账号态）会重建菜单节点，需要重新应用。
 *
 * 用 requestAnimationFrame 合并观察回调，避免 dsh 高频重渲染时反复扫描；判据本身幂等
 * （已隐藏的项不会重复处理），因此重复调用无副作用。iframe 重载（切 profile / 工作台）
 * 时重新 attach observer 并再应用一次。
 */
export function AccountMenuGuard() {
  useEffect(() => {
    const frame = document.getElementById("harness-frame") as HTMLIFrameElement | null;
    if (!frame) return;

    let observer: MutationObserver | null = null;
    let raf = 0;

    const apply = (): void => {
      cancelAnimationFrame(raf);
      raf = requestAnimationFrame(() => {
        try {
          applyAccountMenuGuard(frame.contentDocument);
        } catch {
          // iframe 尚未加载完成 / 跨域：下一轮观察再试。
        }
      });
    };

    const attach = (): void => {
      apply();
      observer?.disconnect();
      observer = null;
      const doc = frame.contentDocument;
      if (!doc?.body) return;
      observer = new MutationObserver(apply);
      observer.observe(doc.body, {
        childList: true,
        subtree: true,
      });
    };

    attach();
    frame.addEventListener("load", attach);

    return () => {
      cancelAnimationFrame(raf);
      observer?.disconnect();
      frame.removeEventListener("load", attach);
    };
  }, []);

  return null;
}
