import { useEffect, useRef, useState } from "react";
import { useHarness } from "../store";
import type { LocalCapabilityItem, LocalInstallOutcome } from "../types";

/**
 * 本地安装 tab：装「管控端目录之外」的插件/技能，以及拉取管理员共享给本机的能力。
 *
 * 三条口径：
 *  1. 安装包在选择时由前端读成字节、交给 Rust 暂存：WebView 拿不到真实路径，
 *     也不为此引入文件对话框插件；
 *  2. 安装前先按目标 profile / 技能根查同名，冲突直接报错，保证同一维度内不重复；
 *  3. 装完是否上传到管控端由设置里的开关决定（默认上传）；上传失败不回滚本地安装。
 */
function readAsBase64(file: File): Promise<string> {
  return new Promise((resolve, reject) => {
    const reader = new FileReader();
    reader.onload = () => {
      const result = String(reader.result ?? "");
      const comma = result.indexOf(",");
      resolve(comma >= 0 ? result.slice(comma + 1) : result);
    };
    reader.onerror = () => reject(reader.error ?? new Error("读取文件失败"));
    reader.readAsDataURL(file);
  });
}

function outcomeText(
  t: (key: string, vars?: Record<string, string | number>) => string,
  r: LocalInstallOutcome
): string {
  if (!r.ok) return r.message ?? t("localInstall.failed");
  if (r.uploaded) return t("localInstall.doneUploaded", { name: r.name });
  if (r.uploadError) return t("localInstall.doneUploadFailed", { name: r.name, error: r.uploadError });
  return t("localInstall.done", { name: r.name });
}

export function LocalCapabilityTab({
  installedNames,
  onInstalled,
}: {
  installedNames: Set<string>;
  onInstalled: () => void;
}) {
  const {
    state,
    t,
    installLocalPluginFromFile,
    installLocalSkillFromFiles,
    installSharedLocalCapability,
    listLocalCapabilities,
    removeLocalSkill,
  } = useHarness();

  const [busy, setBusy] = useState<"plugin" | "skill" | "shared" | "">("");
  const [message, setMessage] = useState<{ text: string; ok: boolean } | null>(null);
  const [shared, setShared] = useState<LocalCapabilityItem[]>([]);
  const [sharedError, setSharedError] = useState("");
  const pluginInputRef = useRef<HTMLInputElement | null>(null);
  const skillInputRef = useRef<HTMLInputElement | null>(null);

  // 目录选择靠 webkitdirectory，它不是标准 React 属性，只能在挂载后写到 DOM 上。
  useEffect(() => {
    const input = skillInputRef.current;
    if (input) {
      input.setAttribute("webkitdirectory", "");
      input.setAttribute("directory", "");
    }
  }, []);

  async function refreshShared(): Promise<void> {
    try {
      setShared(await listLocalCapabilities());
      setSharedError("");
    } catch (error) {
      setShared([]);
      setSharedError(error instanceof Error ? error.message : String(error));
    }
  }

  useEffect(() => {
    void refreshShared();
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [state.activeProfile, state.activeWorkspace]);

  async function handlePluginPick(event: React.ChangeEvent<HTMLInputElement>): Promise<void> {
    const file = event.target.files?.[0];
    event.target.value = "";
    if (!file) return;
    const stem = file.name.replace(/\.(tar\.gz|tgz)$/i, "");
    if (installedNames.has(stem.toLowerCase())) {
      setMessage({
        text: t("localInstall.duplicatePlugin", { name: stem }),
        ok: false,
      });
      return;
    }
    setBusy("plugin");
    setMessage(null);
    try {
      const result = await installLocalPluginFromFile(file.name, await readAsBase64(file));
      setMessage({ text: outcomeText(t, result), ok: result.ok });
      if (result.ok) onInstalled();
    } catch (error) {
      setMessage({ text: error instanceof Error ? error.message : String(error), ok: false });
    } finally {
      setBusy("");
    }
  }

  async function handleSkillPick(event: React.ChangeEvent<HTMLInputElement>): Promise<void> {
    const picked = Array.from(event.target.files ?? []);
    event.target.value = "";
    if (picked.length === 0) return;
    setBusy("skill");
    setMessage(null);
    try {
      const files = await Promise.all(
        picked.map(async (file) => ({
          // webkitRelativePath 形如 `my-skill/SKILL.md`，保留它才能还原目录结构
          path: file.webkitRelativePath || file.name,
          dataBase64: await readAsBase64(file),
        }))
      );
      const result = await installLocalSkillFromFiles(files);
      setMessage({ text: outcomeText(t, result), ok: result.ok });
      if (result.ok) onInstalled();
    } catch (error) {
      setMessage({ text: error instanceof Error ? error.message : String(error), ok: false });
    } finally {
      setBusy("");
    }
  }

  async function handleSharedInstall(item: LocalCapabilityItem): Promise<void> {
    setBusy("shared");
    setMessage(null);
    try {
      const result = await installSharedLocalCapability(item);
      setMessage({ text: outcomeText(t, result), ok: result.ok });
      if (result.ok) onInstalled();
    } catch (error) {
      setMessage({ text: error instanceof Error ? error.message : String(error), ok: false });
    } finally {
      setBusy("");
    }
  }

  async function handleRemoveSkill(name: string): Promise<void> {
    try {
      await removeLocalSkill(name);
      onInstalled();
      setMessage({ text: t("localInstall.removed", { name }), ok: true });
    } catch (error) {
      setMessage({ text: error instanceof Error ? error.message : String(error), ok: false });
    }
  }

  return (
    <div className="local-capability">
      <div className="recipe-intro">
        <p className="recipe-note">{t("localInstall.note")}</p>
        <p className="setting-note">{t("localInstall.uploadHint")}</p>
      </div>

      <div className="local-install-grid">
        <section className="local-install-card">
          <h3>{t("localInstall.pluginTitle")}</h3>
          <p className="setting-note">{t("localInstall.pluginHint")}</p>
          <button
            className="primary-button compact-button"
            disabled={busy !== ""}
            onClick={() => pluginInputRef.current?.click()}
          >
            {busy === "plugin" ? t("localInstall.installing") : t("localInstall.pickPlugin")}
          </button>
          <input
            ref={pluginInputRef}
            type="file"
            accept=".tgz,.gz,application/gzip"
            style={{ display: "none" }}
            onChange={(e) => void handlePluginPick(e)}
          />
        </section>

        <section className="local-install-card">
          <h3>{t("localInstall.skillTitle")}</h3>
          <p className="setting-note">{t("localInstall.skillHint")}</p>
          <button
            className="primary-button compact-button"
            disabled={busy !== ""}
            onClick={() => skillInputRef.current?.click()}
          >
            {busy === "skill" ? t("localInstall.installing") : t("localInstall.pickSkill")}
          </button>
          <input
            ref={skillInputRef}
            type="file"
            multiple
            style={{ display: "none" }}
            onChange={(e) => void handleSkillPick(e)}
          />
        </section>
      </div>

      {message ? (
        <p className={`recipe-install-result ${message.ok ? "ok" : "fail"}`} role="status">
          {message.text}
        </p>
      ) : null}

      <div className="local-shared-head">
        <h3>{t("localInstall.sharedTitle")}</h3>
        <button
          className="toolbar-button compact-button"
          disabled={busy !== ""}
          onClick={() => void refreshShared()}
        >
          {t("localInstall.refresh")}
        </button>
      </div>
      <p className="setting-note">{t("localInstall.sharedHint")}</p>
      {sharedError ? (
        <p className="setting-note" style={{ color: "var(--danger)" }}>
          {sharedError}
        </p>
      ) : null}
      {shared.length === 0 && !sharedError ? (
        <p className="setting-note">{t("localInstall.sharedEmpty")}</p>
      ) : null}
      <div className="recipe-grid">
        {shared.map((item) => (
          <article className="recipe-card market-card" key={item.capUid}>
            <div className="recipe-card-heading">
              <strong>{item.capName}</strong>
              <span className="recipe-version-badge">{item.capVersion}</span>
            </div>
            <div className="recipe-meta">
              <span className="recipe-type-badge">
                {item.capType === "SKILL" ? t("localInstall.typeSkill") : t("localInstall.typePlugin")}
              </span>
              <span className="recipe-author">
                {item.matchedBy === "OWNER" ? t("localInstall.mine") : t("localInstall.sharedBy", { name: item.ownerName })}
              </span>
            </div>
            {item.description ? <p className="recipe-desc">{item.description}</p> : null}
            <div className="recipe-actions">
              <button
                className="primary-button compact-button"
                disabled={busy !== ""}
                onClick={() => void handleSharedInstall(item)}
              >
                {t("localInstall.install")}
              </button>
              {item.capType === "SKILL" ? (
                <button
                  className="toolbar-button compact-button"
                  disabled={busy !== ""}
                  onClick={() => void handleRemoveSkill(item.capName)}
                >
                  {t("localInstall.remove")}
                </button>
              ) : null}
            </div>
          </article>
        ))}
      </div>
    </div>
  );
}
