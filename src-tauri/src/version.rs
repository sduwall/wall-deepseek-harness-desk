#![allow(unused_imports)] // 兄弟模块 glob 导入属有意设计，未用到的不产生告警
use crate::prelude::*;

use crate::config::*;
use crate::models::*;
use crate::net::*;
use crate::util::*;
use crate::dsh::*;
use crate::runtime::*;
use crate::update::*;
use crate::window::*;
use crate::platform::*;
use crate::tray::*;

pub(crate) fn version_parts(value: &str) -> (Vec<u64>, Vec<String>) {
    let normalized = value.trim().trim_start_matches(['v', 'V']);
    let mut parts = normalized.splitn(2, '-');
    let core = parts
        .next()
        .unwrap_or_default()
        .split('.')
        .map(|part| part.parse::<u64>().unwrap_or(0))
        .collect::<Vec<_>>();
    let prerelease = parts
        .next()
        .unwrap_or_default()
        .split('.')
        .filter(|part| !part.is_empty())
        .map(str::to_string)
        .collect::<Vec<_>>();
    (core, prerelease)
}


pub(crate) fn compare_versions(candidate: &str, current: &str) -> VersionOrdering {
    let (candidate_core, candidate_pre) = version_parts(candidate);
    let (current_core, current_pre) = version_parts(current);
    let core_len = candidate_core.len().max(current_core.len());
    for index in 0..core_len {
        let candidate_value = candidate_core.get(index).copied().unwrap_or(0);
        let current_value = current_core.get(index).copied().unwrap_or(0);
        match candidate_value.cmp(&current_value) {
            VersionOrdering::Equal => {}
            ordering => return ordering,
        }
    }

    match (candidate_pre.is_empty(), current_pre.is_empty()) {
        (true, false) => return VersionOrdering::Greater,
        (false, true) => return VersionOrdering::Less,
        _ => {}
    }
    for index in 0..candidate_pre.len().max(current_pre.len()) {
        let Some(candidate_value) = candidate_pre.get(index) else {
            return VersionOrdering::Less;
        };
        let Some(current_value) = current_pre.get(index) else {
            return VersionOrdering::Greater;
        };
        match (candidate_value.parse::<u64>(), current_value.parse::<u64>()) {
            (Ok(candidate_number), Ok(current_number)) => {
                match candidate_number.cmp(&current_number) {
                    VersionOrdering::Equal => {}
                    ordering => return ordering,
                }
            }
            (Ok(_), Err(_)) => return VersionOrdering::Less,
            (Err(_), Ok(_)) => return VersionOrdering::Greater,
            (Err(_), Err(_)) => match candidate_value.cmp(current_value) {
                VersionOrdering::Equal => {}
                ordering => return ordering,
            },
        }
    }
    VersionOrdering::Equal
}


pub fn is_newer_version(candidate: &str, current: &str) -> bool {
    compare_versions(candidate, current) == VersionOrdering::Greater
}


/// Pick the newest version among the npm dist-tags the harness team
/// publishes. New release candidates are tagged `next` first while `latest`
/// still points at the previous one (e.g. `0.1.0-rc.8` published as `next`
/// while `latest` is still `0.1.0-rc.7`); reading only `latest` would miss a
/// brand-new rc. This returns the newer of the two, or whichever is present.
pub fn newest_published_version(latest: Option<&str>, next: Option<&str>) -> Option<String> {
    match (latest, next) {
        (Some(latest), Some(next)) => {
            if is_newer_version(next, latest) {
                Some(next.to_string())
            } else {
                Some(latest.to_string())
            }
        }
        (Some(latest), None) => Some(latest.to_string()),
        (None, Some(next)) => Some(next.to_string()),
        (None, None) => None,
    }
}


/// 该 dsh 版本是否落在客户端维护的兼容区间内。
///
/// 口径：主版本、次版本都与 DSH_COMPATIBLE_MAJOR / MINOR 相同，且不低于
/// DSH_COMPATIBLE_MIN。区间外的版本（例如将来的 0.3.x）一律不参与安装与更新，
/// 宁可停在旧版本，也不要装一个客户端驱动不起来的 dsh。
pub(crate) fn is_compatible_dsh_version(version: &str) -> bool {
    if !is_safe_package_version(version) {
        return false;
    }
    let (core, _) = version_parts(version);
    // 缺主次版本号的（"1" 这种）按不兼容处理，不做猜测。
    let (Some(major), Some(minor)) = (core.first(), core.get(1)) else {
        return false;
    };
    *major == DSH_COMPATIBLE_MAJOR
        && *minor == DSH_COMPATIBLE_MINOR
        && compare_versions(version, DSH_COMPATIBLE_MIN) != VersionOrdering::Less
}


/// 候选里最大的版本号（不做兼容过滤），用于「npm 上还有更新版本」的提示。
pub(crate) fn newest_version<'a, I>(versions: I) -> Option<String>
where
    I: IntoIterator<Item = &'a str>,
{
    versions
        .into_iter()
        .fold(None, |best: Option<String>, version| match best {
            Some(current) if !is_newer_version(version, &current) => Some(current),
            _ => Some(version.to_string()),
        })
}


/// 候选里最大的「兼容」版本；区间内一个都没有时返回 None（由调用方决定是报错
/// 还是退回随包兜底版本）。
pub(crate) fn newest_compatible_dsh_version<'a, I>(versions: I) -> Option<String>
where
    I: IntoIterator<Item = &'a str>,
{
    newest_version(
        versions
            .into_iter()
            .filter(|version| is_compatible_dsh_version(version)),
    )
}


pub fn is_safe_package_version(version: &str) -> bool {
    !version.is_empty()
        && version.len() < 128
        && !version.contains('/')
        && !version.contains('\\')
        && !version.contains("..")
        && !version.chars().any(char::is_whitespace)
}


pub(crate) fn release_version(release: &GithubRelease) -> String {
    release.tag_name.trim_start_matches(['v', 'V']).to_string()
}


#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn compatible_range_is_the_02_line_with_a_floor() {
        // 区间内
        assert!(is_compatible_dsh_version("0.2.2-rc.5"));
        assert!(is_compatible_dsh_version("0.2.2"));
        assert!(is_compatible_dsh_version("0.2.3-alpha.1"));
        // 低于下界
        assert!(!is_compatible_dsh_version("0.2.0"));
        assert!(!is_compatible_dsh_version("0.2.2-rc.4"));
        // 次版本更高的线（客户端尚未验证）
        assert!(!is_compatible_dsh_version("0.3.0"));
        assert!(!is_compatible_dsh_version("0.1.2-rc.1"));
        // 主版本更高 / 缺段 / 明显非法
        assert!(!is_compatible_dsh_version("1.2.0"));
        assert!(!is_compatible_dsh_version("0.2"));
        assert!(!is_compatible_dsh_version(""));
        assert!(!is_compatible_dsh_version("../0.2.2"));
    }

    #[test]
    fn fallback_version_must_stay_compatible() {
        // 兜底常量一旦飘出区间，「npm 查不到」时就会装一个客户端不认的版本。
        assert!(is_compatible_dsh_version(DSH_VERSION));
    }

    #[test]
    fn newest_compatible_skips_out_of_range_versions() {
        let published = [
            "0.1.2-rc.1",
            "0.2.2-rc.4",
            "0.2.2-rc.5",
            "0.2.3-alpha.2",
            "0.2.3-alpha.4",
            "0.3.0",
        ];
        assert_eq!(
            newest_compatible_dsh_version(published).as_deref(),
            Some("0.2.3-alpha.4")
        );
        // 全部落在区间外时返回 None，由调用方退回兜底而不是硬装
        assert_eq!(newest_compatible_dsh_version(["0.3.0", "1.0.0"]), None);
        // 未过滤的最大值仍能拿到，用于「有更新但不兼容」的提示
        assert_eq!(newest_version(published).as_deref(), Some("0.3.0"));
    }
}

