const TEST_APP_MANIFEST: &str = r#"<assembly xmlns="urn:schemas-microsoft-com:asm.v1" manifestVersion="1.0">
  <dependency>
    <dependentAssembly>
      <assemblyIdentity
        type="win32"
        name="Microsoft.Windows.Common-Controls"
        version="6.0.0.0"
        processorArchitecture="*"
        publicKeyToken="6595b64144ccf1df"
        language="*"
      />
    </dependentAssembly>
  </dependency>
</assembly>
"#;

fn main() {
    tauri_build::try_build(tauri_build::Attributes::new().app_manifest(
        tauri_build::AppManifest::new().commands(&[
            "harness_status",
            "runtime_status",
            "install_runtime",
            "check_app_update",
            "install_app_update",
            "check_dsh_update",
            "install_dsh_update",
            "get_update_source_config",
            "save_update_source_provider",
            "save_update_source_mirror",
            "open_release_page",
            "open_releases_page",
            "open_runtime_directory",
            "open_logs_directory",
            "set_launch_at_login",
            "start_harness",
            "restart_harness",
            "stop_harness",
            "harness_logs",
            "clear_harness_logs",
            "window_minimize",
            "window_toggle_maximize",
            "window_hide",
            "window_start_dragging",
            "set_memory_saver",
            "set_dock_visibility",
            "set_dock_icon_variant",
            "set_notification_prefs",
            "notification_prefs",
            "set_language",
            "import_recipe",
            "set_safe_mode",
            "list_profiles",
            "set_active_profile",
            "export_config",
            "list_backups",
            "import_config",
            "backup_dir_path",
            "list_profile_plugins",
            "list_installed_skills",
            "uninstall_plugin",
            "install_plugin",
            "delete_profile",
            "notify_user",
            "get_cloud_config",
            "save_cloud_config",
            "sso_get_status",
            "sso_bootstrap",
            "sso_save_config",
            "sso_login",
            "sso_login_with_password",
            "sso_logout",
            "sso_enter_guest_mode",
            "sso_exit_guest_mode",
            "cloud_status",
            "cloud_release_latest",
            "cloud_release_list",
            "project_dir_status",
            "project_dir_candidates",
            "project_dir_repair",
            "feedback_submit",
            "feedback_list",
            "feedback_detail",
            "feedback_followup",
            "feedback_upload_attachment",
            "feedback_download_attachment",
            "set_telemetry_enabled",
            "set_session_report_enabled",
            "cloud_capability_get",
            "cloud_capability_upload",
            "get_client_context",
            "cloud_notice_get",
            "cloud_notice_post",
            "compat_fix_ticket",
            "compat_fix_withdraw",
            "compat_fix_mine",
            "ui_policy",
            "config_sync_upload",
            "config_sync_download",
            "get_device_id",
            "download_plugin",
            "materialize_workspace",
            "workspace_patch_path",
            "log_workspace_failure",
            "set_active_workspace",
            "get_active_workspace",
            "log_debug_message",
            "get_runtime_preference",
            "set_runtime_preference",
            "get_langfuse_config",
            "set_langfuse_config",
        ]),
    ))
    .expect("failed to run tauri-build");

    // Windows: cargo test 的测试 exe 不是 bin 目标，tauri-build/embed-resource
    // 编译的资源（.res，内含 Common-Controls v6 manifest）只会挂到 bins
    // （cargo:rustc-link-arg-bins）。lib 的单元测试 exe 因此拿不到 manifest →
    // comctl32 落到 v5 → TaskDialogIndirect 无法解析 →
    // 加载期 0xc0000139 (STATUS_ENTRYPOINT_NOT_FOUND)。
    //
    // 用 `cargo:rustc-link-arg-tests`（仅作用于测试目标，正式构建零影响）给
    // 测试 exe 单独嵌一份 Common-Controls v6 manifest。多个 /MANIFESTINPUT 会被
    // link.exe 合并，与 rustc 默认 manifest 无冲突。
    //
    // 配套要求（见 Cargo.toml）：
    //  - bin 必须显式声明且 `test = false`，否则 cargo test 会为 bin 再生成一
    //    个测试 exe（它已通过 tauri-build 的 resource.lib 拿到 manifest），本
    //    指令再塞一份会触发 CVT1100「资源重复」。
    //  - 必须存在显式 `[[test]]` 目标（tests/integration_tests.rs，由 cargo 自动
    //    发现为 [[test]]），cargo 才认 `rustc-link-arg-tests`（它只认 manifest 里
    //    显式声明的 test 目标，lib 的隐式单元测试不算，否则报
    //    "does not have a test target"）。
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        let manifest_path = std::path::Path::new(&std::env::var("OUT_DIR").unwrap())
            .join("test-windows-app.manifest");
        std::fs::write(&manifest_path, TEST_APP_MANIFEST).expect("write test manifest");
        println!("cargo:rustc-link-arg-tests=/MANIFEST:EMBED");
        println!(
            "cargo:rustc-link-arg-tests=/MANIFESTINPUT:{}",
            manifest_path.display()
        );
    }
}
