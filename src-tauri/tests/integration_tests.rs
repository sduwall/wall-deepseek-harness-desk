// 集成测试（显式 [[test]] 目标）。
//
// 为什么放在 tests/ 而不是 lib 内的 `#[cfg(test)] mod tests`：
// 本项目的测试 exe 链接了 tauri/wry，运行期需要 Common-Controls v6 manifest
// 才能解析 comctl32 的 TaskDialogIndirect（否则加载期 0xc0000139 崩）。tauri-build
// 的 manifest 只挂到 bins（cargo:rustc-link-arg-bins），lib 单元测试 harness
// 收不到；build.rs 用 cargo:rustc-link-arg-tests 给「显式 [[test]] 目标」单独嵌
// 一份 manifest 即可根治，且不影响 `cargo build`/`tauri build` 正式构建。
//
// 集成测试只能访问 lib 的 `pub` 项，故被引用项已改为 `pub`。

use std::collections::VecDeque;
use std::fs;
use std::path::Path;
use std::process::{Command, Stdio};
use std::time::Duration;

use axum::Router;
use axum::http::StatusCode;
use axum::routing::get;
use serde_json::json;
use sha2::{Digest, Sha256};
use tauri::test::mock_app;
use tauri::utils::Theme;
use tauri::window::Color;
use tokio::net::TcpListener;

use tauri_app_lib::config::{PORT_END, PORT_START};
use tauri_app_lib::dsh::{
    dsh_candidates, dsh_supports_no_open, dsh_web_arguments, extract_announced_web_token,
    interaction_key, is_managed_harness_command, is_new_interaction, MAX_SEEN_INTERACTIONS,
};
use tauri_app_lib::models::{is_safe_repo_segment, GithubAsset, UpdateSourceConfig};
use tauri_app_lib::net::macos_proxy_url_from_scutil;
use tauri_app_lib::update::{
    download_update_asset, fetch_sha256_sidecar, is_retryable_download_error, update_error_detail,
    update_root, update_source_urls, verify_sha256,
};
use tauri_app_lib::version::{is_newer_version, is_safe_package_version, newest_published_version};
use tauri_app_lib::window::{hidden_window_action, window_background_color, HiddenWindowAction};

#[test]
fn web_token_extraction_from_announced_url() {
    // 标准 loopback URL，无 LAN 段
    assert_eq!(
        extract_announced_web_token("dsh web: http://127.0.0.1:3080/?token=Abc_-123xyz"),
        Some("Abc_-123xyz".to_string())
    );
    // 带 LAN 段（token 取 loopback 那个，即第一个 URL）
    assert_eq!(
        extract_announced_web_token(
            "dsh web: http://127.0.0.1:3080/?token=Lp1 (LAN: http://10.0.0.7:3080/?token=Lp2)"
        ),
        Some("Lp1".to_string())
    );
    // token 不是第一个查询参数
    assert_eq!(
        extract_announced_web_token("dsh web: http://127.0.0.1:3080/?foo=1&token=Tk9&bar=2"),
        Some("Tk9".to_string())
    );
    // 旧版 dsh：无 token query → None
    assert_eq!(
        extract_announced_web_token("dsh web: http://127.0.0.1:3080/"),
        None
    );
    // 完全不相关的行
    assert_eq!(extract_announced_web_token("some other stdout line"), None);
    // 空 token 值不接受
    assert_eq!(
        extract_announced_web_token("dsh web: http://127.0.0.1:3080/?token="),
        None
    );
}

#[test]
fn window_background_colors_follow_system_theme() {
    assert_eq!(
        window_background_color(Theme::Light),
        Color(245, 245, 247, 255)
    );
    assert_eq!(window_background_color(Theme::Dark), Color(28, 28, 30, 255));
}

#[test]
fn memory_saver_destroys_hidden_webview() {
    assert_eq!(
        hidden_window_action(true),
        HiddenWindowAction::DestroyWebview
    );
    assert_eq!(hidden_window_action(false), HiddenWindowAction::Hide);
}

#[test]
fn reversed_port_range_is_empty() {
    // 端口扫描固定使用正向区间 PORT_START..=PORT_END；反向
    // RangeInclusive 不会产出任何端口，避免反向扫描误选端口。
    assert_eq!((PORT_END..=PORT_START).next(), None);
}

#[test]
fn dsh_candidates_include_path_entries() {
    let candidates = dsh_candidates(None);
    assert!(!candidates.is_empty());
}

#[test]
fn harness_web_command_uses_profile_mode_without_opening_browser() {
    assert_eq!(
        dsh_web_arguments("web", 3080, true, None),
        vec![
            "--profile",
            "web",
            "--port",
            "3080",
            "--no-open",
        ]
    );
    assert_eq!(
        dsh_web_arguments("web", 3080, false, None),
        vec!["--profile", "web", "--port", "3080"]
    );
    assert!(!dsh_supports_no_open("0.1.0-rc.7"));
    assert!(dsh_supports_no_open("0.1.0-rc.8"));
    assert!(dsh_supports_no_open("0.1.1-rc.1"));
}

#[test]
fn managed_harness_command_requires_exact_path_and_port() {
    let executable = Path::new(
        "/Users/example/Library/Application Support/Wall Harness Desk/runtime/dsh/0.1.0-rc.7/node_modules/.bin/dsh",
    );
    assert!(is_managed_harness_command(
        "node /Users/example/Library/Application Support/Wall Harness Desk/runtime/dsh/0.1.0-rc.7/node_modules/.bin/dsh --profile web --port 3080",
        executable,
        PORT_START,
        PORT_END
    ));
    assert!(is_managed_harness_command(
        "node /Users/example/Library/Application Support/Wall Harness Desk/runtime/dsh/0.1.0-rc.7/node_modules/.bin/dsh web --port 3080",
        executable,
        PORT_START,
        PORT_END
    ));
    assert!(is_managed_harness_command(
        "node /Users/example/Library/Application Support/Wall Harness Desk/runtime/dsh/0.1.0-rc.7/node_modules/.bin/dsh web --port 3080 --no-open",
        executable,
        PORT_START,
        PORT_END
    ));
    assert!(is_managed_harness_command(
        "node /Users/example/Library/Application Support/Wall Harness Desk/runtime/dsh/0.1.0-rc.7/node_modules/.bin/dsh --profile web --port 3080",
        executable,
        PORT_START,
        PORT_END
    ));
    assert!(is_managed_harness_command(
        "node /Users/example/Library/Application Support/Wall Harness Desk/runtime/dsh/0.1.0-rc.7/node_modules/.bin/dsh --profile web --port 3080 --no-open",
        executable,
        PORT_START,
        PORT_END
    ));
    assert!(!is_managed_harness_command(
        "node /Users/example/Library/Application Support/Wall Harness Desk/runtime/dsh/0.1.0-rc.7/node_modules/.bin/dsh web --port 3100",
        executable,
        PORT_START,
        PORT_END
    ));
    assert!(!is_managed_harness_command(
        "node /Users/example/Library/Application Support/Wall Harness Desk/runtime/dsh/0.1.0-rc.7/node_modules/.bin/dsh web --port 3080 --verbose",
        executable,
        PORT_START,
        PORT_END
    ));
    assert!(!is_managed_harness_command(
        "node /tmp/dsh web --port 3080",
        executable,
        PORT_START,
        PORT_END
    ));
}

#[test]
fn versions_compare_numeric_and_prerelease_order() {
    assert!(is_newer_version("0.2.0", "0.1.0"));
    assert!(is_newer_version("0.1.0-rc.10", "0.1.0-rc.6"));
    assert!(is_newer_version("0.1.0", "0.1.0-rc.6"));
    assert!(!is_newer_version("0.1.0-rc.6", "0.1.0"));
    assert!(!is_newer_version("v0.2.0", "0.2.0"));
}

#[test]
fn newest_published_version_prefers_newer_dist_tag() {
    // rc8 is tagged `next` while `latest` still points at rc7.
    assert_eq!(
        newest_published_version(Some("0.1.0-rc.7"), Some("0.1.0-rc.8")).as_deref(),
        Some("0.1.0-rc.8")
    );
    assert_eq!(
        newest_published_version(Some("0.1.0-rc.8"), Some("0.1.0-rc.7")).as_deref(),
        Some("0.1.0-rc.8")
    );
    assert_eq!(
        newest_published_version(Some("0.1.0-rc.8"), Some("0.1.0-rc.8")).as_deref(),
        Some("0.1.0-rc.8")
    );
    assert_eq!(
        newest_published_version(Some("0.1.0-rc.8"), None).as_deref(),
        Some("0.1.0-rc.8")
    );
    assert_eq!(
        newest_published_version(None, Some("0.1.0-rc.8")).as_deref(),
        Some("0.1.0-rc.8")
    );
    assert_eq!(newest_published_version(None, None), None);
}

#[test]
fn package_versions_are_safe_paths() {
    assert!(is_safe_package_version("0.1.0-rc.7"));
    assert!(!is_safe_package_version("../../tmp"));
    assert!(!is_safe_package_version("0.1.0 rc.7"));
}

#[test]
fn macos_system_https_proxy_matches_browser_proxy() {
    let output = r#"
<dictionary> {
  HTTPEnable : 1
  HTTPPort : 7890
  HTTPProxy : 127.0.0.1
  HTTPSEnable : 1
  HTTPSPort : 7890
  HTTPSProxy : 127.0.0.1
}
"#;

    assert_eq!(
        macos_proxy_url_from_scutil(output, "https").as_deref(),
        Some("http://127.0.0.1:7890")
    );
}

#[test]
fn request_send_failures_are_retryable() {
    assert!(is_retryable_download_error(
        "error sending request for url (https://github.com/example)"
    ));
}

#[test]
#[cfg(target_os = "macos")]
fn app_update_selects_the_current_macos_architecture() {
    let release = GithubRelease {
        tag_name: "v0.3.9".to_string(),
        html_url: "https://github.com/example/release".to_string(),
        body: None,
        draft: false,
        prerelease: false,
        assets: vec![
            GithubAsset {
                name: "DeepSeek.Harness.Desk_x64.app.tar.gz".to_string(),
                browser_download_url: "https://example/x64".to_string(),
                digest: None,
                size: None,
            },
            GithubAsset {
                name: "DeepSeek.Harness.Desk_aarch64.app.tar.gz".to_string(),
                browser_download_url: "https://example/aarch64".to_string(),
                digest: None,
                size: None,
            },
        ],
    };
    let selected = platform_app_asset(&release).expect("architecture asset");

    #[cfg(target_arch = "aarch64")]
    assert!(selected.name.ends_with("_aarch64.app.tar.gz"));
    #[cfg(target_arch = "x86_64")]
    assert!(selected.name.ends_with("_x64.app.tar.gz"));
}

#[test]
fn update_source_builds_gitee_private_urls() {
    let cfg = UpdateSourceConfig {
        provider: String::new(),
        owner: "sduwall".to_string(),
        repo: "wall-deepseek-harness-desk".to_string(),
        access_token: "secret".to_string(),
        mirror: String::new(),
    };
    assert!(cfg.is_gitee());
    assert_eq!(
        cfg.releases_latest_url(),
        "https://gitee.com/api/v5/repos/sduwall/wall-deepseek-harness-desk/releases/latest"
    );
    assert_eq!(
        cfg.releases_page_url(),
        "https://gitee.com/sduwall/wall-deepseek-harness-desk/releases"
    );
}

#[test]
fn update_source_supports_github_provider() {
    let cfg = UpdateSourceConfig {
        provider: "github".to_string(),
        owner: "sduwall".to_string(),
        repo: "wall-deepseek-harness-desk".to_string(),
        access_token: String::new(),
        mirror: String::new(),
    };
    assert!(!cfg.is_gitee());
    assert_eq!(
        cfg.releases_latest_url(),
        "https://api.github.com/repos/sduwall/wall-deepseek-harness-desk/releases/latest"
    );
    assert_eq!(
        cfg.releases_page_url(),
        "https://github.com/sduwall/wall-deepseek-harness-desk/releases"
    );
}

#[test]
fn repo_segments_reject_unsafe_input() {
    assert!(is_safe_repo_segment("sduwall"));
    assert!(is_safe_repo_segment("my-repo_01.x"));
    assert!(!is_safe_repo_segment(""));
    assert!(!is_safe_repo_segment("sduwall/repo"));
    assert!(!is_safe_repo_segment("repo?x=1"));
    assert!(!is_safe_repo_segment("repo#frag"));
}

#[test]
fn interaction_keys_are_stable_and_unique() {
    let approval = json!({ "approvalId": "approval-1" });
    assert_eq!(interaction_key(&approval, "rpc-a"), "a:approval-1");

    let question = json!({ "questions": [{ "id": "q-1", "question": "继续？" }] });
    assert_eq!(interaction_key(&question, "rpc-a"), "q:q-1");

    // Unknown shapes fall back to the wire rpcId and stay distinct.
    let fallback = json!({});
    assert_eq!(interaction_key(&fallback, "rpc-a"), "q:rpc-a");
    assert_ne!(interaction_key(&fallback, "rpc-a"), interaction_key(&fallback, "rpc-b"));
}

#[test]
fn interaction_dedup_is_bounded() {
    let mut seen = VecDeque::new();
    assert!(is_new_interaction(&mut seen, "a:1"));
    assert!(!is_new_interaction(&mut seen, "a:1"));
    assert!(is_new_interaction(&mut seen, "a:2"));
    for index in 0..MAX_SEEN_INTERACTIONS {
        assert!(is_new_interaction(&mut seen, &format!("k:{index}")));
    }
    assert!(seen.len() <= MAX_SEEN_INTERACTIONS);
    // A key evicted by the bound is treated as new again.
    assert!(is_new_interaction(&mut seen, "a:1"));
}


// ===== 双源更新（P1b）验证 =====
// 说明：download_update_asset / download_update_asset_from 需要真实 AppHandle<Wry>，
// 单元测试里拿不到（tauri::test 只给 MockRuntime），故编排层（主源失败回退备用源）
// 走手动 E2E；这里对三个纯逻辑/网络单元做真实可跑的断言：
//   1) mirror_asset_url —— 备用源地址推导（双源选择）
//   2) verify_sha256    —— 落地包完整性校验
//   3) fetch_sha256_sidecar —— <url>.sha256 旁注拉取与解析（不需要 AppHandle）

#[test]
fn mirror_asset_url_is_none_without_https_mirror() {
    let asset = GithubAsset {
        name: "app.zip".to_string(),
        browser_download_url: "https://github.com/o/r/releases/download/v1/app.zip".to_string(),
        digest: None,
        size: None,
    };
    let unset = UpdateSourceConfig {
        provider: String::new(),
        owner: "o".to_string(),
        repo: "r".to_string(),
        access_token: String::new(),
        mirror: String::new(),
    };
    assert_eq!(unset.mirror_asset_url(&asset), None);
    // 仅接受 https 备用源；http 视为未配置，保持单源。
    let http = UpdateSourceConfig {
        provider: String::new(),
        owner: "o".to_string(),
        repo: "r".to_string(),
        access_token: String::new(),
        mirror: "http://mirror.example.com".to_string(),
    };
    assert_eq!(http.mirror_asset_url(&asset), None);
}

#[test]
fn mirror_asset_url_swaps_host_keeping_path_and_query() {
    let asset = GithubAsset {
        name: "app.zip".to_string(),
        browser_download_url:
            "https://github.com/o/r/releases/download/v1/app.zip?token=abc".to_string(),
        digest: None,
        size: None,
    };
    let cfg = UpdateSourceConfig {
        provider: "github".to_string(),
        owner: "o".to_string(),
        repo: "r".to_string(),
        access_token: String::new(),
        mirror: "https://mirror.example.com".to_string(),
    };
    // 仅替换 scheme://host[:port]，保留 /path?query，使同一更新包在备用源同路径可下载。
    assert_eq!(
        cfg.mirror_asset_url(&asset),
        Some("https://mirror.example.com/o/r/releases/download/v1/app.zip?token=abc".to_string())
    );
}

#[test]
fn update_source_urls_orders_primary_then_mirror() {
    let asset = GithubAsset {
        name: "app.zip".to_string(),
        browser_download_url: "https://github.com/o/r/releases/download/v1/app.zip".to_string(),
        digest: None,
        size: None,
    };
    let primary = asset.browser_download_url.clone();

    // 未配置 mirror → 单源（主源）。
    let single = UpdateSourceConfig {
        provider: String::new(),
        owner: "o".to_string(),
        repo: "r".to_string(),
        access_token: String::new(),
        mirror: String::new(),
    };
    assert_eq!(update_source_urls(&single, &asset), vec![primary.clone()]);

    // https mirror → [主源, 备用源]（顺序即回退优先级）。
    let dual = UpdateSourceConfig {
        provider: String::new(),
        owner: "o".to_string(),
        repo: "r".to_string(),
        access_token: String::new(),
        mirror: "https://mirror.example.com".to_string(),
    };
    assert_eq!(
        update_source_urls(&dual, &asset),
        vec![
            primary.clone(),
            "https://mirror.example.com/o/r/releases/download/v1/app.zip".to_string()
        ]
    );

    // http mirror 视为未配置 → 仍单源。
    let http = UpdateSourceConfig {
        provider: String::new(),
        owner: "o".to_string(),
        repo: "r".to_string(),
        access_token: String::new(),
        mirror: "http://mirror.example.com".to_string(),
    };
    assert_eq!(update_source_urls(&http, &asset), vec![primary]);
}

#[test]
fn sha256_verification_accepts_and_rejects() {
    let dir = std::env::temp_dir().join(format!("whd-sha-test-{}", std::process::id()));
    let _ = std::fs::create_dir_all(&dir);
    let path = dir.join("pkg.bin");
    std::fs::write(&path, b"hello").unwrap();
    // sha256("hello")
    let good = "2cf24dba5fb0a30e26e83b2ac5b9e29e1b161e5c1fa7425e73043362938b9824";
    assert!(verify_sha256(&path, good).is_ok(), "正确摘要应校验通过");
    // 兼容 GitHub/Gitee 常见的 `sha256:<hex>` 前缀写法。
    assert!(
        verify_sha256(&path, &format!("sha256:{good}")).is_ok(),
        "sha256: 前缀摘要应被识别"
    );
    assert!(verify_sha256(&path, "deadbeef").is_err(), "错误摘要应校验失败");
    let _ = std::fs::remove_file(&path);
}

fn sha256_hex_of(data: &[u8]) -> String {
    let mut hasher = Sha256::new();
    hasher.update(data);
    hasher
        .finalize()
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

/// 起一个本地 HTTP 服务，按参数模拟某个“下载源”：asset 与 <asset>.sha256 旁注
/// 各自可返回 200（带 body）或 404（None）。返回监听端口。
async fn spawn_source(asset_body: Option<&'static [u8]>, sidecar_body: Option<String>) -> u16 {
    let router = Router::new()
        .route(
            "/o/r/releases/download/v1/app.zip",
            get(move || async move {
                match asset_body {
                    Some(body) => (StatusCode::OK, body.to_vec()),
                    None => (StatusCode::NOT_FOUND, Vec::new()),
                }
            }),
        )
        .route(
            "/o/r/releases/download/v1/app.zip.sha256",
            get(move || async move {
                match &sidecar_body {
                    Some(body) => (StatusCode::OK, body.clone()),
                    None => (StatusCode::NOT_FOUND, String::new()),
                }
            }),
        );
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    tokio::spawn(async move {
        axum::serve(listener, router).await.unwrap();
    });
    port
}

#[tokio::test]
async fn sha256_sidecar_fetched_and_parsed_from_source() {
    let body = b"update-package-bytes";
    let hex = sha256_hex_of(body);
    let port = spawn_source(Some(body), Some(format!("{hex}  app.zip"))).await;
    let cfg = UpdateSourceConfig {
        provider: "github".to_string(),
        owner: "o".to_string(),
        repo: "r".to_string(),
        access_token: String::new(),
        mirror: String::new(),
    };
    // 直接喂 http:// 本地地址（旁注函数本身不强制 https，仅 download_update_asset
    // 在主流程里要求 mirror 为 https）。断言能正确拉到并解析 64 位 hex。
    let got = fetch_sha256_sidecar(
        &cfg,
        &format!("http://127.0.0.1:{port}/o/r/releases/download/v1/app.zip"),
    )
    .await;
    assert_eq!(got, Some(hex), "应解析出与包内容一致的 sha256 旁注");
}

#[tokio::test]
async fn sha256_sidecar_is_none_when_missing() {
    let port = spawn_source(None, None).await;
    let cfg = UpdateSourceConfig {
        provider: "github".to_string(),
        owner: "o".to_string(),
        repo: "r".to_string(),
        access_token: String::new(),
        mirror: String::new(),
    };
    let got = fetch_sha256_sidecar(
        &cfg,
        &format!("http://127.0.0.1:{port}/o/r/releases/download/v1/app.zip"),
    )
    .await;
    assert_eq!(got, None, "旁注 404 时应跳过校验而非报错");
}

#[tokio::test]
async fn sha256_sidecar_is_none_when_garbage() {
    let port = spawn_source(Some(b"x"), Some("garbage".to_string())).await;
    let cfg = UpdateSourceConfig {
        provider: "github".to_string(),
        owner: "o".to_string(),
        repo: "r".to_string(),
        access_token: String::new(),
        mirror: String::new(),
    };
    let got = fetch_sha256_sidecar(
        &cfg,
        &format!("http://127.0.0.1:{port}/o/r/releases/download/v1/app.zip"),
    )
    .await;
    assert_eq!(got, None, "非 64 位 hex 的旁注应被忽略");
}

// 双源更新端到端回退：主源不可达 -> 自动切换 https 备用源并校验 sha256。
//
// 该测试真实启动 scripts/mock-mirror.mjs（自签 HTTPS 本地镜像），并通过
// WHD_TEST_ACCEPT_INVALID_TLS 让 reqwest 接受自签证书（仅测试进程生效，生产默认
// 仍走完整校验）。主源指向不可达端口触发连接失败，断言最终从备用源成功下载、
// 内容一致、且 sha256 旁注校验通过。无需改动 hosts 即可验证编排层回退。
#[tokio::test]
async fn dual_source_fallback_uses_https_mirror_on_primary_failure() {
    std::env::set_var("WHD_TEST_ACCEPT_INVALID_TLS", "1");

    // 选一个空闲端口给本地自签 HTTPS 镜像。
    let probe = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let mirror_port = probe.local_addr().unwrap().port();
    drop(probe);

    let script = Path::new(env!("CARGO_MANIFEST_DIR")).join("../scripts/mock-mirror.mjs");
    assert!(script.exists(), "mock-mirror.mjs 缺失：{:?}", script);

    const CONTENT: &str = "wall-harness-desk-update-payload-v1";
    let mut child = Command::new("node")
        .arg(&script)
        .arg("--port")
        .arg(mirror_port.to_string())
        .arg("--asset")
        .arg("app-update.zip")
        .arg("--content")
        .arg(CONTENT)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("启动本地 HTTPS 镜像失败：请确认 node 在 PATH 中");

    // 等待镜像监听就绪（轮询 TCP 连接，最多 10s）。
    let mut waited = 0_u64;
    loop {
        if tokio::net::TcpStream::connect(("127.0.0.1", mirror_port)).await.is_ok() {
            break;
        }
        if waited >= 10_000 {
            let _ = child.kill();
            panic!("本地 HTTPS 镜像未在 10s 内就绪");
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
        waited += 50;
    }

    let app = mock_app();
    let handle = app.handle().clone();

    // 主源故意指向不可达端口（连接被拒）；mirror 仅替换 host 为本地 https 镜像。
    let asset = GithubAsset {
        name: "app-update.zip".to_string(),
        browser_download_url: "http://127.0.0.1:1/app-update.zip".to_string(),
        digest: None,
        size: None,
    };
    let cfg = UpdateSourceConfig {
        provider: "github".to_string(),
        owner: "sduwall".to_string(),
        repo: "wall-deepseek-harness-desk".to_string(),
        access_token: String::new(),
        mirror: format!("https://127.0.0.1:{mirror_port}"),
    };

    let dest = update_root().join("fallback-test-app-update.zip");
    // 与生产一致：下载前先创建 update_root 目录（update.rs 中 install_app_update
    // 同样会 create_dir_all），否则 fs::File::create 会因父目录不存在而 os error 3。
    fs::create_dir_all(dest.parent().unwrap()).expect("创建测试更新目录失败");
    let result = download_update_asset(&handle, &cfg, &asset, &dest).await;

    // 先读取验证内容，再清理镜像进程与临时文件。
    let content_ok = fs::read(&dest)
        .map(|bytes| bytes.as_slice() == CONTENT.as_bytes())
        .unwrap_or(false);
    let _ = fs::remove_file(&dest);
    let _ = fs::remove_dir(dest.parent().unwrap());
    let _ = child.kill();

    result.expect("双源回退下载应成功（主源失败 -> 备用源 succeed）");
    assert!(content_ok, "回退下载的内容应来自备用源且与预期一致");
}

#[test]
fn update_error_detail_extracts_server_message() {
    // Gitee 令牌过期的真实响应体：细节必须透传，用户才能知道是令牌问题。
    assert_eq!(
        update_error_detail(r#"{"message":"401 Unauthorized: Access token is expired"}"#),
        Some("401 Unauthorized: Access token is expired".to_string())
    );
    // GitHub 风格错误体同样取 message 字段。
    assert_eq!(
        update_error_detail(r#"{"message":"Bad credentials"}"#),
        Some("Bad credentials".to_string())
    );
    // 非 JSON 错误体（如代理返回的 HTML）折叠空白后原样透出，但不吞掉信息。
    assert_eq!(
        update_error_detail("  <html>\n  502 Bad Gateway\n</html>  "),
        Some("<html> 502 Bad Gateway </html>".to_string())
    );
    // 空体 / 无 message 字段 / 空 message：返回 None，调用方退回通用文案。
    assert_eq!(update_error_detail(""), None);
    assert_eq!(update_error_detail("   "), None);
    assert_eq!(update_error_detail(r#"{"error":"oops"}"#), None);
    assert_eq!(update_error_detail(r#"{"message":""}"#), None);
    // 超长体截断到 120 字符，避免整页 HTML 塞进 UI 状态行。
    let long = format!(r#"{{"message":"{}"}}"#, "x".repeat(500));
    assert_eq!(update_error_detail(&long).map(|s| s.chars().count()), Some(120));
}
