// 本地自签 HTTPS 镜像 mock 服务器 —— 仅用于双源更新回退的端到端测试。
//
// 用法：
//   node scripts/mock-mirror.mjs --port <PORT> --asset <NAME> --content <BODY>
//
// 行为：
//   GET /<NAME>            -> 200, body = <BODY>
//   GET /<NAME>.sha256     -> 200, body = <BODY> 的 sha256 hex（业界常见旁注文件格式）
//   stdout 监听就绪后打印：READY <PORT>
//
// 证书为自签（scripts/fixtures/mock-mirror-{cert,key}.pem），测试期由 Rust 侧
// 通过 WHD_TEST_ACCEPT_INVALID_TLS 跳过证书校验，生产代码不受影响。
//
// 不依赖任何第三方包，使用 Node 内置模块。

import { createServer } from 'node:https';
import { readFileSync } from 'node:fs';
import { fileURLToPath } from 'node:url';
import { dirname, join } from 'node:path';
import { createHash } from 'node:crypto';

const scriptDir = dirname(fileURLToPath(import.meta.url));
const cert = readFileSync(join(scriptDir, 'fixtures', 'mock-mirror-cert.pem'));
const key = readFileSync(join(scriptDir, 'fixtures', 'mock-mirror-key.pem'));

function parseArgs(argv) {
  const out = {};
  for (let i = 0; i < argv.length; i += 1) {
    const arg = argv[i];
    if (arg.startsWith('--')) {
      const name = arg.slice(2);
      const value = argv[i + 1]?.startsWith('--') ? '' : (argv[i + 1] ?? '');
      if (!argv[i + 1]?.startsWith('--')) i += 1;
      out[name] = value;
    }
  }
  return out;
}

const args = parseArgs(process.argv.slice(2));
const port = Number.parseInt(args.port ?? '0', 10);
const asset = args.asset ?? 'app-update.zip';
const content = args.content ?? 'wall-harness-desk-update-payload';

if (!Number.isFinite(port) || port <= 0) {
  console.error('mock-mirror: --port 必须为正整数');
  process.exit(2);
}

const body = Buffer.from(content, 'utf8');
const digest = createHash('sha256').update(body).digest('hex');
const sidecar = `${digest}  ${asset}`;

const server = createServer({ cert, key }, (req, res) => {
  const url = (req.url ?? '').split('?')[0];
  if (url === `/${asset}`) {
    res.writeHead(200, {
      'Content-Type': 'application/octet-stream',
      'Content-Length': body.length,
    });
    res.end(body);
    return;
  }
  if (url === `/${asset}.sha256`) {
    const payload = Buffer.from(sidecar, 'utf8');
    res.writeHead(200, {
      'Content-Type': 'text/plain',
      'Content-Length': payload.length,
    });
    res.end(payload);
    return;
  }
  res.writeHead(404, { 'Content-Type': 'text/plain' });
  res.end('not found');
});

server.listen(port, '127.0.0.1', () => {
  const actual = server.address().port;
  console.log(`READY ${actual}`);
  // 防止事件循环因无引用而退出（保持运行直到父进程 kill）。
});

server.on('error', (error) => {
  console.error(`mock-mirror error: ${error.message}`);
  process.exit(1);
});
