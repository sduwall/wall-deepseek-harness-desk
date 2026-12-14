#!/usr/bin/env python3
"""Re-apply every local customization to dsh after an upgrade.

Why this exists
---------------
Some Harness-side customizations cannot live in this repo — they live inside the
installed dsh packages (for example the sidebar logo in dsh's web bundle).
Upgrading or reinstalling dsh overwrites those files, so after every upgrade:

    <venv>/Scripts/python.exe scripts/patch-dsh.py

This single entry point discovers every dsh installation on the machine and
replays all registered patches. It is safe to run repeatedly: each patch detects
whether it is already applied and is skipped if so.

Adding a new patch
------------------
1. Write a function `def my_patch(bundle: Path, src: str) -> tuple[str, str] | None`.
   Return `(new_source, note)` when you changed something, or `None` when the
   patch is already applied / not relevant.
2. Register it in `PATCHES` below with the file glob it targets.

Patches run against a copy of the file contents, so a failing patch never leaves
a half-written bundle behind.
"""

from __future__ import annotations

import base64
import io
import os
import platform
import re
import shutil
import subprocess
import sys
from pathlib import Path

try:
    from PIL import Image
except ImportError:
    sys.exit("pillow is required: <venv>/Scripts/python.exe -m pip install pillow")

PROJECT_ROOT = Path(__file__).resolve().parent.parent
WALL_SOURCE = PROJECT_ROOT / "src-tauri" / "assets" / "wall-icon-1024.png"
BACKUP_SUFFIX = ".bak-original"


# --------------------------------------------------------------------------- #
# discovery
# --------------------------------------------------------------------------- #

APP_IDENTIFIER = "com.sduwall.wall-deepseek-harness-desk"


def npm_global_root() -> Path | None:
    """Ask npm for the global module root — the most reliable cross-platform cue."""
    npm = shutil.which("npm")
    if not npm:
        return None
    try:
        done = subprocess.run(
            [npm, "root", "-g"], capture_output=True, text=True, timeout=30
        )
    except (OSError, subprocess.SubprocessError):
        return None
    value = (done.stdout or "").strip()
    return Path(value) if done.returncode == 0 and value else None


def dsh_asset_dirs() -> list[Path]:
    """Every dsh web-frontend assets directory installed on this machine.

    Covers the three packaging targets:
      - Windows: %APPDATA%\\npm\\... and the app's LOCALAPPDATA data dir
      - macOS:   /usr/local, /opt/homebrew, nvm, ~/.npm-global and
                 ~/Library/Application Support/<app id>
      - Linux:   /usr/local, /usr/lib and XDG data/config dirs
    A globally installed dsh and a dsh managed by the app are both found.
    """
    home = Path.home()
    system = platform.system()
    roots: list[Path] = []

    npm_root = npm_global_root()
    if npm_root:
        roots.append(npm_root / "@deepseek-ai")

    if system == "Windows":
        appdata = Path(os.environ.get("APPDATA") or home / "AppData" / "Roaming")
        localappdata = Path(os.environ.get("LOCALAPPDATA") or home / "AppData" / "Local")
        roots += [
            appdata / "npm" / "node_modules" / "@deepseek-ai",
            localappdata / APP_IDENTIFIER,
            appdata / APP_IDENTIFIER,
        ]
    elif system == "Darwin":
        roots += [
            Path("/usr/local/lib/node_modules/@deepseek-ai"),
            Path("/opt/homebrew/lib/node_modules/@deepseek-ai"),
            home / ".npm-global" / "lib" / "node_modules" / "@deepseek-ai",
            home / "Library" / "Application Support" / APP_IDENTIFIER,
        ]
        # nvm keeps one node_modules tree per installed node version
        nvm_root = home / ".nvm" / "versions" / "node"
        if nvm_root.is_dir():
            roots += sorted(nvm_root.glob("*/lib/node_modules/@deepseek-ai"))
    else:  # Linux and friends
        roots += [
            Path("/usr/local/lib/node_modules/@deepseek-ai"),
            Path("/usr/lib/node_modules/@deepseek-ai"),
            home / ".npm-global" / "lib" / "node_modules" / "@deepseek-ai",
            home / ".local" / "share" / APP_IDENTIFIER,
            home / ".config" / APP_IDENTIFIER,
        ]

    dirs: list[Path] = []
    seen: set[Path] = set()
    for root in roots:
        if not root.exists():
            continue
        try:
            found = root.rglob("dsh-web-frontend/dist/assets")
        except (PermissionError, OSError):
            continue
        for d in found:
            if d.is_dir() and d not in seen:
                seen.add(d)
                dirs.append(d)
    return dirs


# --------------------------------------------------------------------------- #
# patch: sidebar logo (DeepSeek whale wordmark -> wall brand icon)
# --------------------------------------------------------------------------- #

# Anchored on the clip id, not on path data, so it survives dsh asset changes.
WHALE_RE = re.compile(
    r'(f\.jsx\("g",\{clipPath:"url\(#dsh-wordmark-whale-clip\)",children:)'
    r'f\.jsx\("path",\{d:"[^"]*",fill:"[^"]*"\}\)\}'
)
DATA_URI_MARKER = "data:image/png;base64,"


def wall_data_uri() -> str:
    if not WALL_SOURCE.exists():
        raise RuntimeError(f"wall source missing: {WALL_SOURCE}")
    img = Image.open(WALL_SOURCE).convert("RGBA").resize((128, 128), Image.LANCZOS)
    buf = io.BytesIO()
    img.save(buf, format="PNG", optimize=True)
    return DATA_URI_MARKER + base64.b64encode(buf.getvalue()).decode()


def patch_sidebar_logo(bundle: Path, src: str) -> tuple[str, str] | None:
    if "dsh-wordmark-whale-clip" not in src:
        return None  # bundle has no sidebar wordmark
    if DATA_URI_MARKER in src and not WHALE_RE.search(src):
        return None  # already patched

    matches = WHALE_RE.findall(src)
    if len(matches) != 1:
        raise RuntimeError(f"expected 1 whale glyph, found {len(matches)}")

    replacement = (
        matches[0]
        + 'f.jsx("image",{href:"'
        + wall_data_uri()
        + '",x:"0.1416",y:"3.52185",width:"23.16",height:"17.0435",'
        'preserveAspectRatio:"xMidYMid meet"})}'
    )
    return WHALE_RE.sub(replacement, src, count=1), "whale wordmark -> wall icon"


# --------------------------------------------------------------------------- #
# registry: (name, file glob, patch function)
# --------------------------------------------------------------------------- #

PATCHES: list[tuple[str, str, object]] = [
    ("sidebar-wall-logo", "index-*.js", patch_sidebar_logo),
]


def main() -> int:
    dirs = dsh_asset_dirs()
    if not dirs:
        print("no dsh installation found; nothing to patch")
        return 1

    applied = skipped = failed = 0
    for assets in dirs:
        print(f"\n[{assets}]")
        for name, pattern, patch_fn in PATCHES:
            targets = [p for p in sorted(assets.glob(pattern)) if not p.name.endswith(BACKUP_SUFFIX)]
            if not targets:
                continue
            for bundle in targets:
                try:
                    src = bundle.read_text(encoding="utf-8")
                    result = patch_fn(bundle, src)  # type: ignore[operator]
                    if result is None:
                        print(f"  =  {name}: already applied ({bundle.name})")
                        skipped += 1
                        continue
                    new_src, note = result
                    backup = bundle.with_name(bundle.name + BACKUP_SUFFIX)
                    if not backup.exists():
                        backup.write_text(src, encoding="utf-8", newline="")
                    bundle.write_text(new_src, encoding="utf-8", newline="")
                    print(f"  +  {name}: applied to {bundle.name} — {note}")
                    applied += 1
                except Exception as error:  # keep going; report at the end
                    print(f"  !  {name}: failed on {bundle.name} — {error}")
                    failed += 1

    print(f"\nsummary: {applied} applied, {skipped} already up to date, {failed} failed")
    return 1 if failed else 0


if __name__ == "__main__":
    raise SystemExit(main())
