#![allow(unused_imports)] // 兄弟模块 glob 导入属有意设计，未用到的不产生告警
use crate::prelude::*;

use crate::config::*;
use crate::models::*;
use crate::version::*;
use crate::util::*;
use crate::dsh::*;
use crate::runtime::*;
use crate::update::*;
use crate::window::*;
use crate::platform::*;
use crate::tray::*;

#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
pub fn macos_proxy_url_from_scutil(output: &str, scheme: &str) -> Option<String> {
    let prefix = if scheme.eq_ignore_ascii_case("https") {
        "HTTPS"
    } else {
        "HTTP"
    };
    let value = |key: &str| {
        output.lines().find_map(|line| {
            let (candidate, value) = line.trim().split_once(" : ")?;
            (candidate == key).then(|| value.trim())
        })
    };

    if value(&format!("{prefix}Enable"))? != "1" {
        return None;
    }
    let host = value(&format!("{prefix}Proxy"))?;
    let port = value(&format!("{prefix}Port"))?.parse::<u16>().ok()?;
    let host = if host.contains(':') && !host.starts_with('[') {
        format!("[{host}]")
    } else {
        host.to_string()
    };
    Some(format!("http://{host}:{port}"))
}


#[cfg(target_os = "macos")]
pub(crate) fn macos_system_proxy_output() -> Option<String> {
    let output = hidden_command("/usr/sbin/scutil")
        .arg("--proxy")
        .output()
        .ok()?;
    output
        .status
        .success()
        .then(|| String::from_utf8_lossy(&output.stdout).into_owned())
}


pub(crate) fn outbound_http_client(
    timeout: Duration,
    user_agent: &str,
    http1_only: bool,
) -> Result<reqwest::Client, reqwest::Error> {
    let mut builder = reqwest::Client::builder()
        .timeout(timeout)
        .user_agent(user_agent);
    if http1_only {
        builder = builder.http1_only();
    }

    // 测试期开关：设置环境变量 WHD_TEST_ACCEPT_INVALID_TLS 后允许 reqwest 接受自签
    // /无效证书，仅供本地 HTTPS 镜像的回退端到端测试使用。生产环境不设置该变量，
    // 默认仍执行完整的证书链与主机名校验，行为不变。
    if std::env::var("WHD_TEST_ACCEPT_INVALID_TLS").is_ok() {
        builder = builder.danger_accept_invalid_certs(true);
    }

    #[cfg(target_os = "macos")]
    if let Some(settings) = macos_system_proxy_output() {
        if let Some(proxy_url) = macos_proxy_url_from_scutil(&settings, "http") {
            builder = builder.proxy(reqwest::Proxy::http(proxy_url)?);
        }
        if let Some(proxy_url) = macos_proxy_url_from_scutil(&settings, "https") {
            builder = builder.proxy(reqwest::Proxy::https(proxy_url)?);
        }
    }

    builder.build()
}

