#!/bin/bash
# 诊断 dsh web 的认证 / 跨域行为，定位「客户端里提问看不到回复」的根因。
#
# 原理：dsh web 的 /api 路由有两道闸（见 deepseek-ai/deepseek-harness
# packages/client/connection）：
#   1. isTrustedApiRequest —— Host / Origin / Sec-Fetch-Site fence，不过返回 403
#   2. BrowserAuth.isAuthenticated —— cookie 校验，不过返回 401
#   3. 两道都过 → 查 endpoint，不存在返回 404
# 所以探测一个不存在的 endpoint，用返回码就能精确定位卡在哪一道。
#
# 用法（App 或 dsh web 已经在跑的时候）：
#   bash scripts/diagnose-dsh-web.sh
# 输出直接贴回来即可。

set -u

echo "=============================================="
echo " dsh web 认证 / 跨域诊断"
echo "=============================================="
echo

# ---------- 0. 探测 dsh web 端口 ----------
echo "[0] 探测 dsh web（扫 3080-3099）"
PORT=""
for p in $(seq 3080 3099); do
  code=$(curl -s --noproxy '*' -o /dev/null -w '%{http_code}' --max-time 1 "http://127.0.0.1:$p/" 2>/dev/null)
  if [ "$code" != "000" ]; then PORT=$p; break; fi
done

if [ -z "$PORT" ]; then
  echo "  ❌ 3080-3099 没有服务在监听。"
  echo "     请先启动 App（或手动 dsh web），确认 Harness 状态是「运行中」再跑本脚本。"
  exit 1
fi

BASE="http://127.0.0.1:$PORT"
echo "  ✅ 找到 dsh web: $BASE"
echo

# 顺带打出 dsh 进程命令行，确认它是怎么起的（有没有 --no-open）
echo "  dsh 进程："
ps -axo pid=,ppid=,command= | grep -E 'dsh' | grep -v grep | sed 's/^/    /'
echo

# ---------- 1. 无 cookie 访问 / ----------
echo "[1] 无 cookie 访问 /  （模拟 iframe 首次加载，URL 不带 token）"
code=$(curl -s --noproxy '*' -o /tmp/dsh_root.html -w '%{http_code}' --max-time 5 -D /tmp/dsh_root.h "$BASE/")
echo "  HTTP $code"
echo "  Set-Cookie: $(grep -i '^set-cookie' /tmp/dsh_root.h || echo '(无)')"
echo "  body 前 300 字节："
head -c 300 /tmp/dsh_root.html | sed 's/^/    /'
echo
echo

# ---------- 2. 找 launch token ----------
echo "[2] 从 App 日志里找 launch token"
LOGDIR="$HOME/Library/Logs/DeepSeek Harness Desk"
TOKEN=""
if [ -d "$LOGDIR" ]; then
  TOKEN=$(grep -rhoE 'token=[A-Za-z0-9_-]{16,}' "$LOGDIR" 2>/dev/null | tail -1 | sed 's/.*token=//')
fi
# 兜底：日志里可能是完整 URL
if [ -z "$TOKEN" ]; then
  TOKEN=$(grep -rhoE '127\.0\.0\.1:[0-9]+/\?token=[A-Za-z0-9_-]+' "$LOGDIR" 2>/dev/null | tail -1 | sed 's/.*token=//')
fi
echo "  token: ${TOKEN:-<日志里没找到>}"
echo

: > /tmp/dsh_cookies.txt

# ---------- 3. 带 token 访问 / ----------
if [ -n "$TOKEN" ]; then
  echo "[3] 带 token 访问 /?token=...  （dsh 应返回 303 + Set-Cookie）"
  code=$(curl -s --noproxy '*' -o /dev/null -w '%{http_code}' --max-time 5 -D /tmp/dsh_auth.h \
    -c /tmp/dsh_cookies.txt "$BASE/?token=$TOKEN")
  echo "  HTTP $code"
  echo "  Location: $(grep -i '^location' /tmp/dsh_auth.h || echo '(无)')"
  echo "  Set-Cookie: $(grep -i '^set-cookie' /tmp/dsh_auth.h || echo '(无)')"
  echo
else
  echo "[3] 跳过（没拿到 token）—— 说明 App 的 iframe 加载的是不带 token 的 URL，"
  echo "    首次加载就会撞上 dsh 的 401 认证页。这本身就是一个线索。"
  echo
fi

# ---------- 4~6. 探测 /api ----------
PROBE="$BASE/api/__probe_nonexistent__"

echo "[4] 带 cookie 请求 /api  （模拟：iframe 内 fetch，cookie 正常发出）"
echo -n "  → HTTP "
curl -s --noproxy '*' -o /dev/null -w '%{http_code}\n' --max-time 5 \
  -b /tmp/dsh_cookies.txt -H "Origin: $BASE" "$PROBE"

echo "[5] 无 cookie 请求 /api  （模拟：SameSite=Strict 把 cookie 拦掉的情况）"
echo -n "  → HTTP "
curl -s --noproxy '*' -o /dev/null -w '%{http_code}\n' --max-time 5 \
  -H "Origin: $BASE" "$PROBE"

echo "[6] 无 cookie + Sec-Fetch-Site: cross-site  （模拟：跨站 iframe 内 fetch）"
echo -n "  → HTTP "
curl -s --noproxy '*' -o /dev/null -w '%{http_code}\n' --max-time 5 \
  -H "Origin: $BASE" -H 'Sec-Fetch-Site: cross-site' "$PROBE"

echo "[7] 带 cookie + Origin: tauri://localhost  （模拟：父页 origin 泄漏到请求头）"
echo -n "  → HTTP "
curl -s --noproxy '*' -o /dev/null -w '%{http_code}\n' --max-time 5 \
  -b /tmp/dsh_cookies.txt -H 'Origin: tauri://localhost' "$PROBE"

echo
echo "=============================================="
echo " 判读"
echo "=============================================="
echo "  403  = Host / Origin / Sec-Fetch-Site fence 拒绝  → 跨域问题"
echo "  401  = cookie 认证失败（没发 / 无效）            → SameSite=Strict 嫌疑"
echo "  404  = 两道闸都过了，只是 endpoint 不存在         → 服务端正常"
echo
echo "  [4] 404 而 [5] 401  → 确认：cookie 才是拦路虎（SameSite=Strict）"
echo "  [4] 403             → 确认：跨域 fence 拦住"
echo "  [4][5] 都 404       → 服务端正常，问题在 iframe / WebView 别处"
echo "  [1] 就是 401        → iframe 连页面都没加载，认证都过不去"
