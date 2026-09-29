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


pub(crate) fn is_newer_version(candidate: &str, current: &str) -> bool {
    compare_versions(candidate, current) == VersionOrdering::Greater
}


/// Pick the newest version among the npm dist-tags the harness team
/// publishes. New release candidates are tagged `next` first while `latest`
/// still points at the previous one (e.g. `0.1.0-rc.8` published as `next`
/// while `latest` is still `0.1.0-rc.7`); reading only `latest` would miss a
/// brand-new rc. This returns the newer of the two, or whichever is present.
pub(crate) fn newest_published_version(latest: Option<&str>, next: Option<&str>) -> Option<String> {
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


pub(crate) fn is_safe_package_version(version: &str) -> bool {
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

