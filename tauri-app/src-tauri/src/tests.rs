#![allow(unused_imports)]
use crate::prelude::*;
use crate::config::*;
use crate::models::*;
use crate::net::*;
use crate::version::*;
use crate::util::*;
use crate::dsh::*;
use crate::runtime::*;
use crate::update::*;
use crate::window::*;
use crate::platform::*;
use crate::tray::*;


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
        dsh_web_arguments(3080, true, None),
        vec![
            "--profile",
            "web",
            "--port",
            "3080",
            "--no-open",
        ]
    );
    assert_eq!(
        dsh_web_arguments(3080, false, None),
        vec!["--profile", "web", "--port", "3080"]
    );
    assert!(!dsh_supports_no_open("0.1.0-rc.7"));
    assert!(dsh_supports_no_open("0.1.0-rc.8"));
    assert!(dsh_supports_no_open("0.1.1-rc.1"));
}

#[test]
fn managed_harness_command_requires_exact_path_and_port() {
    let executable = Path::new(
        "/Users/example/Library/Application Support/DeepSeek Harness Desk/runtime/dsh/0.1.0-rc.7/node_modules/.bin/dsh",
    );
    assert!(is_managed_harness_command(
        "node /Users/example/Library/Application Support/DeepSeek Harness Desk/runtime/dsh/0.1.0-rc.7/node_modules/.bin/dsh --profile web --port 3080",
        executable,
        PORT_START,
        PORT_END
    ));
    assert!(is_managed_harness_command(
        "node /Users/example/Library/Application Support/DeepSeek Harness Desk/runtime/dsh/0.1.0-rc.7/node_modules/.bin/dsh web --port 3080",
        executable,
        PORT_START,
        PORT_END
    ));
    assert!(is_managed_harness_command(
        "node /Users/example/Library/Application Support/DeepSeek Harness Desk/runtime/dsh/0.1.0-rc.7/node_modules/.bin/dsh web --port 3080 --no-open",
        executable,
        PORT_START,
        PORT_END
    ));
    assert!(is_managed_harness_command(
        "node /Users/example/Library/Application Support/DeepSeek Harness Desk/runtime/dsh/0.1.0-rc.7/node_modules/.bin/dsh --profile web --port 3080",
        executable,
        PORT_START,
        PORT_END
    ));
    assert!(is_managed_harness_command(
        "node /Users/example/Library/Application Support/DeepSeek Harness Desk/runtime/dsh/0.1.0-rc.7/node_modules/.bin/dsh --profile web --port 3080 --no-open",
        executable,
        PORT_START,
        PORT_END
    ));
    assert!(!is_managed_harness_command(
        "node /Users/example/Library/Application Support/DeepSeek Harness Desk/runtime/dsh/0.1.0-rc.7/node_modules/.bin/dsh web --port 3100",
        executable,
        PORT_START,
        PORT_END
    ));
    assert!(!is_managed_harness_command(
        "node /Users/example/Library/Application Support/DeepSeek Harness Desk/runtime/dsh/0.1.0-rc.7/node_modules/.bin/dsh web --port 3080 --verbose",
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
        repo: "deepseek-harness-desk".to_string(),
        access_token: "secret".to_string(),
    };
    assert!(cfg.is_gitee());
    assert_eq!(
        cfg.releases_latest_url(),
        "https://gitee.com/api/v5/repos/sduwall/deepseek-harness-desk/releases/latest"
    );
    assert_eq!(
        cfg.releases_page_url(),
        "https://gitee.com/sduwall/deepseek-harness-desk/releases"
    );
}

#[test]
fn update_source_supports_github_provider() {
    let cfg = UpdateSourceConfig {
        provider: "github".to_string(),
        owner: "sduwall".to_string(),
        repo: "deepseek-harness-desk".to_string(),
        access_token: String::new(),
    };
    assert!(!cfg.is_gitee());
    assert_eq!(
        cfg.releases_latest_url(),
        "https://api.github.com/repos/sduwall/deepseek-harness-desk/releases/latest"
    );
    assert_eq!(
        cfg.releases_page_url(),
        "https://github.com/sduwall/deepseek-harness-desk/releases"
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
    let approval = serde_json::json!({ "approvalId": "approval-1" });
    assert_eq!(interaction_key(&approval, "rpc-a"), "a:approval-1");

    let question = serde_json::json!({ "questions": [{ "id": "q-1", "question": "继续？" }] });
    assert_eq!(interaction_key(&question, "rpc-a"), "q:q-1");

    // Unknown shapes fall back to the wire rpcId and stay distinct.
    let fallback = serde_json::json!({});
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
