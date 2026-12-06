import { useCallback, useEffect, useState } from "react";
import { useHarness } from "../store";

/** dsh 工作区记录（`<dsh_home>/storages/workspace.json`）里的一条。 */
interface ProjectWorkspace {
  id: string;
  title: string;
  path: string;
  exists: boolean;
}

interface ProjectDirStatus {
  workspaces: ProjectWorkspace[];
  broken: number;
  storagePath: string;
  storageExists: boolean;
  repairedSessions?: number;
}

/**
 * 「对话工作目录不存在」提示卡。
 *
 * 触发场景：dsh 的工作区记录指向的目录被删掉 / 仓库搬了家 / 盘符变了。
 * 此时 dsh 会把不存在的目录当成会话的 working-directory，每轮对话都失败，
 * 而用户只看到一句英文报错（`directory does not exist`），不知道要改什么。
 *
 * 这里给出可执行的处理方案：
 * 1. 自动在同级 / 上一级目录里找同名目录，一键改到新位置；
 * 2. 找不到就让用户手填新路径；
 * 3. 修复会同时改写会话缓存里的旧 cwd，并先备份 workspace.json。
 *
 * 不弹窗、不阻断主界面：卡片常驻左下角，用户可以直接对照着改，
 * 也可以「稍后处理」关掉（只在本次运行内隐藏，下次启动还会提醒）。
 */
export function ProjectDirNotice() {
  const { call } = useHarness();
  const [status, setStatus] = useState<ProjectDirStatus | null>(null);
  const [candidates, setCandidates] = useState<string[]>([]);
  const [manual, setManual] = useState("");
  const [busy, setBusy] = useState<string | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [done, setDone] = useState<string | null>(null);
  const [dismissed, setDismissed] = useState(false);

  const load = useCallback(async () => {
    try {
      const next = (await call("project_dir_status")) as ProjectDirStatus;
      setStatus(next);
      setError(null);
      return next;
    } catch {
      // 读不到状态（dsh 未初始化 / 权限异常）时不打扰用户：这类情况主界面另有提示。
      setStatus(null);
      return null;
    }
  }, [call]);

  useEffect(() => {
    void load();
  }, [load]);

  const firstBroken = status?.workspaces.find((item) => !item.exists) ?? null;

  // 只在「存在失效工作区」时探测候选目录，避免每次启动都扫盘。
  useEffect(() => {
    if (!firstBroken) {
      setCandidates([]);
      return;
    }
    let cancelled = false;
    void (async () => {
      try {
        const list = (await call("project_dir_candidates", {
          brokenPath: firstBroken.path,
        })) as string[];
        if (!cancelled) {
          setCandidates(Array.isArray(list) ? list.filter((item) => item !== firstBroken.path) : []);
        }
      } catch {
        if (!cancelled) setCandidates([]);
      }
    })();
    return () => {
      cancelled = true;
    };
  }, [call, firstBroken?.id, firstBroken?.path]);

  async function repair(workspaceId: string, target: string) {
    if (!target.trim()) return;
    setBusy(target);
    setError(null);
    setDone(null);
    try {
      const next = (await call("project_dir_repair", {
        workspaceId,
        newPath: target.trim(),
      })) as ProjectDirStatus;
      setStatus(next);
      setManual("");
      if (next.broken === 0) {
        setDone("已修复：请重新发起刚才失败的那条消息（工作目录只在新一轮对话里生效）。");
      } else {
        setDone("这一条已修复，下面还有其它工作区需要处理。");
      }
    } catch (e) {
      setError(String(e));
    } finally {
      setBusy(null);
    }
  }

  if (dismissed || !status || status.broken === 0 || !firstBroken) return null;

  const brokenList = status.workspaces.filter((item) => !item.exists);

  return (
    <aside className="project-dir-card" id="project-dir-card" role="alert">
      <div className="project-dir-head">
        <strong>对话工作目录不存在</strong>
        <button
          className="project-dir-close"
          type="button"
          aria-label="稍后处理"
          title="稍后处理"
          onClick={() => setDismissed(true)}
        >
          ×
        </button>
      </div>
      <p className="project-dir-note">
        dsh 把这些目录当作对话的工作目录。目录已不存在时，对话里的命令执行、读写文件都会失败
        （报错形如 working-directory: directory does not exist）。改到真实位置后即可恢复，
        会话里记录的旧路径会一并更新，修改前会自动备份 workspace.json。
      </p>
      <ul className="project-dir-paths">
        {brokenList.map((item) => (
          <li key={item.id}>
            <code>{item.path}</code>
            {item.title ? <span>{item.title}</span> : null}
          </li>
        ))}
      </ul>
      {candidates.length > 0 ? (
        <div className="project-dir-block">
          <small className="project-dir-label">检测到同名目录，可直接改到新位置</small>
          {candidates.map((candidate) => (
            <button
              key={candidate}
              className="project-dir-candidate"
              type="button"
              disabled={busy !== null}
              title={candidate}
              onClick={() => void repair(firstBroken.id, candidate)}
            >
              {busy === candidate ? "正在修复…" : candidate}
            </button>
          ))}
        </div>
      ) : (
        <p className="project-dir-hint">
          没有找到同名目录：仓库可能被改名或换了磁盘，请填新的完整路径。
        </p>
      )}
      <div className="project-dir-manual">
        <input
          value={manual}
          spellCheck={false}
          placeholder="新路径，例如 D:\code\my-repo"
          onChange={(event) => setManual(event.target.value)}
          onKeyDown={(event) => {
            if (event.key === "Enter" && manual.trim() && busy === null) {
              void repair(firstBroken.id, manual);
            }
          }}
        />
        <button
          className="primary-button compact-button"
          type="button"
          disabled={!manual.trim() || busy !== null}
          onClick={() => void repair(firstBroken.id, manual)}
        >
          {busy === manual.trim() && manual.trim() ? "正在修复…" : "使用此路径"}
        </button>
      </div>
      {brokenList.length > 1 ? (
        <p className="project-dir-hint">共 {brokenList.length} 个工作区失效，逐个修复，先处理第一条。</p>
      ) : null}
      <div className="project-dir-foot">
        <button className="project-dir-link" type="button" onClick={() => void load()}>
          重新检测
        </button>
        <span title={status.storagePath}>记录：{status.storagePath}</span>
      </div>
      {error ? (
        <p className="project-dir-error" role="alert">
          {error}
        </p>
      ) : null}
      {done ? <p className="project-dir-done">{done}</p> : null}
    </aside>
  );
}