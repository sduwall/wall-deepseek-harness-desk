// 所有模块共享的外部依赖。各子模块通过 `use crate::prelude::*;` 引入，
// glob 导入不会触发 unused_imports 告警。
pub use serde::{Deserialize, Serialize};
pub use serde_json;
pub use sha2::{Digest, Sha256};
pub use std::cmp::Ordering as VersionOrdering;
pub use std::collections::{HashMap, HashSet, VecDeque};
pub use std::env;
pub use std::fs::{self, OpenOptions};
pub use std::io::{BufRead, BufReader, Read, Write};
pub use std::path::{Path, PathBuf};
pub use std::process::{Child, Command, Stdio};
pub use std::sync::atomic::{AtomicBool, AtomicI64, AtomicU16, AtomicU64, Ordering};
pub use std::sync::{Arc, Mutex};
pub use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

pub use futures_util::StreamExt;
pub use tokio_tungstenite::connect_async;
pub use tauri_plugin_notification::NotificationExt;

#[cfg(target_os = "macos")]
pub use objc2::rc::Retained;
#[cfg(target_os = "macos")]
pub use objc2_foundation::{ns_string, NSObjectNSKeyValueCoding, NSString};
#[cfg(target_os = "macos")]
pub use objc2_web_kit::WKWebViewConfiguration;

pub use tauri::menu::{MenuBuilder, MenuItem, MenuItemKind, SubmenuBuilder};
pub use tauri::tray::{MouseButton, TrayIconBuilder, TrayIconEvent};
pub use tauri::utils::Theme;
pub use tauri::window::Color;
pub use tauri::{
    AppHandle, Emitter, Listener, Manager, RunEvent, State, WebviewWindow, WebviewWindowBuilder,
    WindowEvent,
};
// 让子模块可在函数签名上写 `R: Runtime` 泛型约束（双源更新的下载/校验函数需在
// 测试中以 AppHandle<MockRuntime> 调用，故需 Runtime trait 在作用域）。
pub use tauri::Runtime;
// 仅在 macOS 下被 window.rs 的 title_bar_style() 使用；非 macOS 编译时排除，避免 unused import 告警。
#[cfg(target_os = "macos")]
pub use tauri::TitleBarStyle;
