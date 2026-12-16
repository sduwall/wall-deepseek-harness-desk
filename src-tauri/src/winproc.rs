//! 跨平台进程底层工具：
//! - 抑制子进程崩溃时的系统模态错误框（仅 Windows：SEM_NOGPFAULTERRORBOX）；
//! - 不依赖 taskkill 的进程树终止：Windows 用 Toolhelp32 枚举 + TerminateProcess，
//!   macOS/Linux 用 `ps`/`/proc` 建父子关系 + kill(2) 发 SIGTERM/SIGKILL，
//!   避免 taskkill 在本机 0xc0000005 崩溃弹窗、超时后残留；
//! - 检测某个安装目录下是否仍有运行中的进程（安装前占用预检）。
//!
//! Windows 部分通过 `#[link]` 直接调用 kernel32，Unix 部分仅用 std 与系统 libc 的
//! kill(2)，均不新增 windows-sys/winapi/nix 等依赖。

use std::path::Path;

#[cfg(windows)]
mod ffi {
    use std::ffi::c_void;

    pub(crate) type HANDLE = *mut c_void;
    pub(crate) type DWORD = u32;
    pub(crate) type BOOL = i32;

    pub(crate) const INVALID_HANDLE_VALUE: HANDLE = -1isize as *mut c_void;
    pub(crate) const TH32CS_SNAPPROCESS: DWORD = 0x0000_0002;
    pub(crate) const PROCESS_TERMINATE: DWORD = 0x0001;
    pub(crate) const PROCESS_QUERY_LIMITED_INFORMATION: DWORD = 0x1000;

    #[repr(C)]
    pub(crate) struct PROCESSENTRY32W {
        pub dw_size: DWORD,
        pub cnt_usage: DWORD,
        pub th32_process_id: DWORD,
        pub th32_default_heap_id: usize, // ULONG_PTR
        pub th32_module_id: DWORD,
        pub cnt_threads: DWORD,
        pub th32_parent_process_id: DWORD,
        pub pc_pri_class_base: i32,
        pub dw_flags: DWORD,
        pub sz_exe_file: [u16; 260],
    }

    extern "system" {
        pub(crate) fn SetErrorMode(u_mode: u32) -> u32;
        pub(crate) fn CreateToolhelp32Snapshot(flags: DWORD, process_id: DWORD) -> HANDLE;
        pub(crate) fn Process32FirstW(
            snapshot: HANDLE,
            entry: *mut PROCESSENTRY32W,
        ) -> BOOL;
        pub(crate) fn Process32NextW(
            snapshot: HANDLE,
            entry: *mut PROCESSENTRY32W,
        ) -> BOOL;
        pub(crate) fn OpenProcess(
            access: DWORD,
            inherit_handle: BOOL,
            process_id: DWORD,
        ) -> HANDLE;
        pub(crate) fn TerminateProcess(process: HANDLE, exit_code: u32) -> BOOL;
        pub(crate) fn CloseHandle(object: HANDLE) -> BOOL;
        pub(crate) fn QueryFullProcessImageNameW(
            process: HANDLE,
            flags: DWORD,
            exe_name: *mut u16,
            size: *mut DWORD,
        ) -> BOOL;
    }
}

/// 进程级错误模式：关键错误不弹系统对话框、崩溃不弹 WER 框。
/// 子进程会继承该模式，因此 taskkill/node 崩溃时直接返回退出码，
/// 不会在桌面留下阻塞式「应用程序错误」模态框。
#[cfg(windows)]
pub(crate) fn suppress_error_dialogs() {
    const SEM_FAILCRITICALERRORS: u32 = 0x0001;
    const SEM_NOGPFAULTERRORBOX: u32 = 0x0002;
    // 不使用 SEM_NOOPENFILEERRORBOX（0x8000）：那是软盘/光驱未就绪提示，与本场景无关。
    unsafe {
        ffi::SetErrorMode(SEM_FAILCRITICALERRORS | SEM_NOGPFAULTERRORBOX);
    }
}

#[cfg(not(windows))]
pub(crate) fn suppress_error_dialogs() {}

/// 枚举系统进程，返回 (pid, ppid)。快照失败返回 None。
#[cfg(windows)]
fn snapshot_processes() -> Option<Vec<(u32, u32)>> {
    unsafe {
        let snapshot = ffi::CreateToolhelp32Snapshot(ffi::TH32CS_SNAPPROCESS, 0);
        if snapshot == ffi::INVALID_HANDLE_VALUE || snapshot.is_null() {
            return None;
        }

        let mut entry: ffi::PROCESSENTRY32W = std::mem::zeroed();
        entry.dw_size = std::mem::size_of::<ffi::PROCESSENTRY32W>() as u32;

        let mut result = Vec::new();
        if ffi::Process32FirstW(snapshot, &mut entry) != 0 {
            loop {
                result.push((entry.th32_process_id, entry.th32_parent_process_id));
                if ffi::Process32NextW(snapshot, &mut entry) == 0 {
                    break;
                }
            }
        }
        let _ = ffi::CloseHandle(snapshot);
        Some(result)
    }
}

/// 递归终止 root_pid 及其所有后代进程（先子后父）。
///
/// 返回 true 表示进程快照成功（调用方无需再退回 taskkill）；
/// 单个进程打开/终止失败（权限不足、已退出）会被忽略。
#[cfg(windows)]
pub(crate) fn kill_process_tree(root_pid: u32) -> bool {
    use std::collections::HashMap;

    let Some(processes) = snapshot_processes() else {
        return false;
    };

    let mut children: HashMap<u32, Vec<u32>> = HashMap::new();
    for (pid, ppid) in &processes {
        children.entry(*ppid).or_default().push(*pid);
    }

    // DFS 收集整棵子树（含 root），再逆序终止，避免父进程先死导致子进程被孤儿化。
    let mut ordered = Vec::new();
    let mut frontier = vec![root_pid];
    while let Some(pid) = frontier.pop() {
        ordered.push(pid);
        if let Some(kids) = children.get(&pid) {
            frontier.extend(kids.iter().copied());
        }
    }

    for pid in ordered.into_iter().rev() {
        unsafe {
            let handle = ffi::OpenProcess(ffi::PROCESS_TERMINATE, 0, pid);
            if !handle.is_null() && handle != ffi::INVALID_HANDLE_VALUE {
                let _ = ffi::TerminateProcess(handle, 1);
                let _ = ffi::CloseHandle(handle);
            }
        }
    }
    true
}

#[cfg(unix)]
pub(crate) fn kill_process_tree(root_pid: u32) -> bool {
    unix::kill_process_tree(root_pid)
}

#[cfg(not(any(windows, unix)))]
pub(crate) fn kill_process_tree(_root_pid: u32) -> bool {
    false
}

/// 取某个进程的可执行文件完整路径；失败返回 None。
#[cfg(windows)]
fn process_image_path(pid: u32) -> Option<String> {
    unsafe {
        let handle = ffi::OpenProcess(ffi::PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
        if handle.is_null() || handle == ffi::INVALID_HANDLE_VALUE {
            return None;
        }
        let mut buffer = [0u16; 1024];
        let mut size = buffer.len() as u32;
        let ok = ffi::QueryFullProcessImageNameW(
            handle,
            0,
            buffer.as_mut_ptr(),
            &mut size,
        );
        let _ = ffi::CloseHandle(handle);
        if ok == 0 {
            return None;
        }
        let len = size as usize;
        Some(String::from_utf16_lossy(&buffer[..len]))
    }
}

/// 若有进程的可执行镜像位于 `dir` 之下，返回第一个命中的镜像路径（用于安装前占用提示）。
/// 受保护进程查询失败会被跳过；没有命中返回 None。
#[cfg(windows)]
pub(crate) fn any_process_under_dir(dir: &Path) -> Option<String> {
    let dir_lower = dir.to_string_lossy().to_lowercase();
    let Some(processes) = snapshot_processes() else {
        return None;
    };
    for (pid, _) in processes {
        if let Some(image) = process_image_path(pid) {
            let image_lower = image.to_lowercase();
            if image_lower.starts_with(&dir_lower) {
                return Some(image);
            }
        }
    }
    None
}

#[cfg(unix)]
pub(crate) fn any_process_under_dir(dir: &Path) -> Option<String> {
    unix::any_process_under_dir(dir)
}

#[cfg(not(any(windows, unix)))]
pub(crate) fn any_process_under_dir(_dir: &Path) -> Option<String> {
    None
}

/// macOS / Linux 实现：进程树回收与安装目录占用检测。
#[cfg(unix)]
mod unix {
    use std::collections::HashMap;
    #[cfg(target_os = "linux")]
    use std::fs;
    use std::path::{Path, PathBuf};
    use std::process::Command;
    use std::time::{Duration, Instant};

    // 不引入 libc/nix 依赖：Unix 上 extern "C" 函数由系统 libc 提供 kill(2)。
    extern "C" {
        fn kill(pid: i32, sig: i32) -> i32;
    }

    const SIGTERM: i32 = 15;
    const SIGKILL: i32 = 9;
    const TERM_WAIT: Duration = Duration::from_millis(800);
    const POLL_INTERVAL: Duration = Duration::from_millis(50);
    const EPERM: i32 = 1;

    /// kill(pid, 0) 仅做存在性/权限检查：成功或 EPERM 都说明进程仍存在。
    fn process_exists(pid: u32) -> bool {
        if unsafe { kill(pid as i32, 0) } == 0 {
            return true;
        }
        std::io::Error::last_os_error().raw_os_error() == Some(EPERM)
    }

    /// 用 `ps -eo pid=,ppid=` 建立 ppid -> 子进程列表（macOS/Linux 均支持）。
    /// 极简环境缺少 ps 时返回空表，调用方仍可直接终止根进程。
    fn ppid_map() -> HashMap<u32, Vec<u32>> {
        let mut map = HashMap::new();
        let Ok(output) = Command::new("ps").args(["-eo", "pid=,ppid="]).output() else {
            return map;
        };
        if !output.status.success() {
            return map;
        }
        let text = String::from_utf8_lossy(&output.stdout);
        for line in text.lines() {
            let mut it = line.split_whitespace();
            let (Some(pid), Some(ppid)) = (it.next(), it.next()) else {
                continue;
            };
            if let (Ok(pid), Ok(ppid)) = (pid.parse::<u32>(), ppid.parse::<u32>()) {
                map.entry(ppid).or_default().push(pid);
            }
        }
        map
    }

    /// 返回 root 的全部后代（不含 root），顺序为“最深的在前”，便于先杀子进程。
    fn descendants_deep_first(root: u32) -> Vec<u32> {
        let children = ppid_map();
        let mut preorder = Vec::new();
        let mut stack = vec![root];
        while let Some(pid) = stack.pop() {
            preorder.push(pid);
            if let Some(kids) = children.get(&pid) {
                for kid in kids.iter().rev() {
                    stack.push(*kid);
                }
            }
        }
        preorder.reverse();
        preorder.into_iter().filter(|&pid| pid != root).collect()
    }

    pub(crate) fn kill_process_tree(root_pid: u32) -> bool {
        let descendants = descendants_deep_first(root_pid);

        // 先礼貌终止整棵树（SIGTERM），给 npm/node 清理临时文件与子进程的机会。
        for &pid in &descendants {
            unsafe {
                kill(pid as i32, SIGTERM);
            }
        }
        unsafe {
            kill(root_pid as i32, SIGTERM);
        }

        // 最多等待 800ms，全部退出则提前结束。
        let deadline = Instant::now() + TERM_WAIT;
        loop {
            let root_alive = process_exists(root_pid);
            let kids_alive = descendants.iter().any(|&pid| process_exists(pid));
            if !root_alive && !kids_alive {
                break;
            }
            if Instant::now() >= deadline {
                break;
            }
            std::thread::sleep(POLL_INTERVAL);
        }

        // 仍存活的强杀（先子后父）。
        for &pid in &descendants {
            if process_exists(pid) {
                unsafe {
                    kill(pid as i32, SIGKILL);
                }
            }
        }
        if process_exists(root_pid) {
            unsafe {
                kill(root_pid as i32, SIGKILL);
            }
        }
        true
    }

    fn canonical(path: &Path) -> PathBuf {
        path.canonicalize().unwrap_or_else(|_| path.to_path_buf())
    }

    /// 从命令行参数中找位于 root 下的绝对路径 token，命中返回其规范化路径。
    fn scan_tokens<'a>(
        tokens: impl Iterator<Item = &'a str>,
        root: &Path,
    ) -> Option<String> {
        for token in tokens {
            let token = token.trim_matches('"').trim_matches('\'');
            if token.is_empty() || !token.starts_with('/') {
                // 相对路径在不掌握目标进程 cwd 时无法可靠解析，跳过。
                continue;
            }
            let path = canonical(Path::new(token));
            if path.starts_with(root) {
                return Some(path.display().to_string());
            }
        }
        None
    }

    /// Linux：/proc 提供 exe/cwd/cmdline，比 ps 更精确，能覆盖
    /// “可执行文件是系统 node、但脚本或工作目录在安装目录”的情况。
    #[cfg(target_os = "linux")]
    fn linux_scan(root: &Path) -> Option<String> {
        let entries = fs::read_dir("/proc").ok()?;
        for entry in entries.flatten() {
            let pid_str = entry.file_name().to_string_lossy().into_owned();
            if !pid_str.chars().all(|c| c.is_ascii_digit()) {
                continue;
            }
            let proc_dir = entry.path();

            if let Ok(exe) = fs::read_link(proc_dir.join("exe")) {
                let exe = canonical(&exe);
                if exe.starts_with(root) {
                    return Some(exe.display().to_string());
                }
            }
            if let Ok(cwd) = fs::read_link(proc_dir.join("cwd")) {
                let cwd = canonical(&cwd);
                if cwd.starts_with(root) {
                    return Some(cwd.display().to_string());
                }
            }
            if let Ok(cmdline) = fs::read(proc_dir.join("cmdline")) {
                let tokens = cmdline
                    .split(|&b| b == 0)
                    .filter_map(|bytes| std::str::from_utf8(bytes).ok());
                if let Some(hit) = scan_tokens(tokens, root) {
                    return Some(hit);
                }
            }
        }
        None
    }

    /// macOS（及其它非 Linux Unix）：用 ps 命令行做 best-effort 匹配。
    /// macOS 的 ps 不直接暴露 cwd/exe 完整路径，因此只匹配绝对路径参数。
    fn ps_scan(root: &Path) -> Option<String> {
        let output = Command::new("ps")
            .args(["-axo", "pid=,args="])
            .output()
            .ok()?;
        if !output.status.success() {
            return None;
        }
        let text = String::from_utf8_lossy(&output.stdout);
        for line in text.lines() {
            let mut it = line.split_whitespace();
            let _pid = it.next();
            let args: Vec<&str> = it.collect();
            if let Some(hit) = scan_tokens(args.into_iter(), root) {
                return Some(hit);
            }
        }
        None
    }

    pub(crate) fn any_process_under_dir(dir: &Path) -> Option<String> {
        let root = canonical(dir);

        // Linux 优先用 /proc（exe/cwd/cmdline）；不可读时再用 ps 兜底。
        #[cfg(target_os = "linux")]
        if let Some(hit) = linux_scan(&root) {
            return Some(hit);
        }

        ps_scan(&root)
    }
}
