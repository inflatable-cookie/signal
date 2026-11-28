#[path = "support/public_host_edge_plugins/mod.rs"]
mod public_host_edge_plugins_support;
#[path = "support/public_host_edge_sandbox_broker.rs"]
mod public_host_edge_sandbox_broker_support;

use public_host_edge_plugins_support::{
    temp_public_local_au_scan_root, temp_public_local_vst3_scan_root,
};
use public_host_edge_sandbox_broker_support::{
    resolve_sandbox_broker_binary, run_public_sandbox_broker, SandboxBrokerEnvGuard,
};
use signal_host_local::LocalRuntimeHost;
use signal_plugin::PluginFormat;
use signal_runtime::{
    PluginSandboxLifecycleStage, PluginSandboxSpec, PluginSandboxTransportStage, PluginScanRequest,
    RuntimeConfig, RuntimeSupervisorApi, SignalRuntime,
};

#[test]
fn local_public_host_edge_can_drive_sandbox_broker_process_truth() {
    let output = run_public_sandbox_broker("status\nattach\nrun\nteardown\nshutdown\n");

    assert!(
        output.status.success(),
        "sandbox broker should succeed: {}",
        String::from_utf8_lossy(&output.stderr)
    );

    let stdout = String::from_utf8(output.stdout).expect("sandbox broker stdout should be utf8");
    assert!(stdout.contains("state=starting"));
    assert!(stdout.contains("state=ready"));
    assert!(stdout.contains("state=attached"));
    assert!(stdout.contains("detail=lease_attached"));
    assert!(stdout.contains("state=running"));
    assert!(stdout.contains("shm_block_roundtrip"));
    assert!(stdout.contains("execution_complete|processed_blocks=8"));
    assert!(stdout.contains("state=teardown_complete"));
    assert!(stdout.contains("detail=lease_cleanup_ok"));
    assert!(stdout.contains("state=shutdown"));
}

#[test]
fn local_public_host_edge_sees_timeout_cleanup_from_sandbox_broker_process() {
    let output = run_public_sandbox_broker("attach\nrun-timeout\nteardown\nshutdown\n");

    assert!(
        output.status.success(),
        "sandbox broker timeout run should succeed: {}",
        String::from_utf8_lossy(&output.stderr)
    );

    let stdout = String::from_utf8(output.stdout).expect("sandbox broker stdout should be utf8");
    assert!(stdout.contains("state=timed_out"));
    assert!(stdout.contains("timeout=recoverable"));
    assert!(stdout.contains("reattached_after_timeout"));
    assert!(stdout.contains("detail=lease_cleanup_ok"));
    assert!(stdout.contains("state=shutdown"));
}

#[test]
fn local_public_host_edge_can_route_vst3_sandbox_through_broker_process() {
    let _guard = SandboxBrokerEnvGuard::enable_for_workspace_broker();
    let runtime = SignalRuntime::new(RuntimeConfig::local(48_000, 512));
    let mut host = LocalRuntimeHost::new(runtime);
    let scan_root = temp_public_local_vst3_scan_root();

    host.start_plugin_scan(PluginScanRequest {
        roots: vec![scan_root.root()],
        formats: vec![PluginFormat::Vst3],
    })
    .expect("public local broker-backed vst3 scan should succeed");
    host.ensure_plugin_sandbox(PluginSandboxSpec {
        sandbox_id: "public-host-edge-local-vst3-broker".into(),
        plugin_format: PluginFormat::Vst3,
        plugin_type_id: Some("plugin:vst3:instrument".into()),
    })
    .expect("public local broker-backed vst3 sandbox ensure should succeed");

    let report = host.supervisor_report();
    let sandbox = report
        .observation
        .plugin_lifecycle_snapshot
        .sandboxes
        .iter()
        .find(|sandbox| sandbox.sandbox_id == "public-host-edge-local-vst3-broker")
        .expect("broker-backed local sandbox should be exported");
    assert_eq!(
        sandbox.lifecycle_stage,
        Some(PluginSandboxLifecycleStage::TransportAttached)
    );
    assert_eq!(
        sandbox.transport_stage,
        Some(PluginSandboxTransportStage::Attached)
    );
    assert_eq!(sandbox.readiness_state.as_deref(), Some("Ready"));

    host.teardown_plugin_sandbox("public-host-edge-local-vst3-broker")
        .expect("broker-backed local sandbox teardown should succeed");

    let report = host.supervisor_report();
    let sandbox = report
        .observation
        .plugin_lifecycle_snapshot
        .sandboxes
        .iter()
        .find(|sandbox| sandbox.sandbox_id == "public-host-edge-local-vst3-broker")
        .expect("broker-backed local sandbox should stay exported");
    assert_eq!(
        sandbox.lifecycle_stage,
        Some(PluginSandboxLifecycleStage::InstanceDestroyed)
    );
    assert_eq!(
        sandbox.transport_stage,
        Some(PluginSandboxTransportStage::Detached)
    );
}

#[test]
fn local_public_host_edge_resets_vst3_continuity_after_broker_reattach() {
    let _guard = SandboxBrokerEnvGuard::enable_for_workspace_broker();
    let runtime = SignalRuntime::new(RuntimeConfig::local(48_000, 512));
    let mut host = LocalRuntimeHost::new(runtime);
    let scan_root = temp_public_local_vst3_scan_root();

    host.start_plugin_scan(PluginScanRequest {
        roots: vec![scan_root.root()],
        formats: vec![PluginFormat::Vst3],
    })
    .expect("public local broker-backed vst3 scan should succeed");

    let sandbox_id = "public-host-edge-local-vst3-broker-reset";
    host.ensure_plugin_sandbox(PluginSandboxSpec {
        sandbox_id: sandbox_id.into(),
        plugin_format: PluginFormat::Vst3,
        plugin_type_id: Some("plugin:vst3:instrument".into()),
    })
    .expect("first public local broker-backed vst3 sandbox ensure should succeed");
    host.teardown_plugin_sandbox(sandbox_id)
        .expect("first broker-backed local sandbox teardown should succeed");

    host.ensure_plugin_sandbox(PluginSandboxSpec {
        sandbox_id: sandbox_id.into(),
        plugin_format: PluginFormat::Vst3,
        plugin_type_id: Some("plugin:vst3:instrument".into()),
    })
    .expect("second public local broker-backed vst3 sandbox ensure should succeed");

    let report = host.supervisor_report();
    let sandbox = report
        .observation
        .plugin_lifecycle_snapshot
        .sandboxes
        .iter()
        .find(|sandbox| sandbox.sandbox_id == sandbox_id)
        .expect("broker-backed local reset sandbox should be exported");
    assert_eq!(
        sandbox.lifecycle_stage,
        Some(PluginSandboxLifecycleStage::TransportAttached)
    );
    assert_eq!(
        sandbox.transport_stage,
        Some(PluginSandboxTransportStage::Attached)
    );

    host.teardown_plugin_sandbox(sandbox_id)
        .expect("second broker-backed local sandbox teardown should succeed");
}

#[test]
fn local_public_host_edge_can_route_au_sandbox_through_broker_process() {
    let _guard = SandboxBrokerEnvGuard::enable_for_workspace_broker();
    let runtime = SignalRuntime::new(RuntimeConfig::local(48_000, 512));
    let mut host = LocalRuntimeHost::new(runtime);
    let scan_root = temp_public_local_au_scan_root();

    host.start_plugin_scan(PluginScanRequest {
        roots: vec![scan_root.root()],
        formats: vec![PluginFormat::Au],
    })
    .expect("public local broker-backed au scan should succeed");
    host.ensure_plugin_sandbox(PluginSandboxSpec {
        sandbox_id: "public-host-edge-local-au-broker".into(),
        plugin_format: PluginFormat::Au,
        plugin_type_id: Some("plugin:au:instrument".into()),
    })
    .expect("public local broker-backed au sandbox ensure should succeed");

    let report = host.supervisor_report();
    let sandbox = report
        .observation
        .plugin_lifecycle_snapshot
        .sandboxes
        .iter()
        .find(|sandbox| sandbox.sandbox_id == "public-host-edge-local-au-broker")
        .expect("broker-backed local au sandbox should be exported");
    assert_eq!(
        sandbox.lifecycle_stage,
        Some(PluginSandboxLifecycleStage::TransportAttached)
    );
    assert_eq!(
        sandbox.transport_stage,
        Some(PluginSandboxTransportStage::Attached)
    );
    assert_eq!(sandbox.readiness_state.as_deref(), Some("Ready"));

    host.teardown_plugin_sandbox("public-host-edge-local-au-broker")
        .expect("broker-backed local au sandbox teardown should succeed");

    let report = host.supervisor_report();
    let sandbox = report
        .observation
        .plugin_lifecycle_snapshot
        .sandboxes
        .iter()
        .find(|sandbox| sandbox.sandbox_id == "public-host-edge-local-au-broker")
        .expect("broker-backed local au sandbox should stay exported");
    assert_eq!(
        sandbox.lifecycle_stage,
        Some(PluginSandboxLifecycleStage::InstanceDestroyed)
    );
    assert_eq!(
        sandbox.transport_stage,
        Some(PluginSandboxTransportStage::Detached)
    );
}

#[test]
fn sandbox_broker_binary_resolution_respects_target_dir_triple_and_canonicalizes() {
    use std::ffi::OsStr;
    use std::fs;
    use std::path::{Path, PathBuf};
    use std::time::{SystemTime, UNIX_EPOCH};

    struct TempDir(PathBuf);
    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    let stamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .expect("system time should advance")
        .as_nanos();
    let root = TempDir(std::env::temp_dir().join(format!(
        "signal-broker-resolve-{}-{stamp}",
        std::process::id()
    )));
    let workspace = root.0.join("workspace");
    let broker_name = format!("signal-plugin-sandbox{}", std::env::consts::EXE_SUFFIX);

    // Plant a stale binary in <workspace>/target/quick/ to ensure an explicit
    // CARGO_TARGET_DIR never falls back to it.
    let stale_broker = workspace.join("target").join("quick").join(&broker_name);
    fs::create_dir_all(stale_broker.parent().expect("parent")).expect("create stale dir");
    fs::write(&stale_broker, b"stale").expect("write stale broker");

    let build_exe = root
        .0
        .join("oxide-build")
        .join("quick")
        .join("deps")
        .join("host_test");
    fs::create_dir_all(build_exe.parent().expect("parent")).expect("create build dir");
    fs::write(&build_exe, b"exe").expect("write fake test exe");

    // 1. Explicit CARGO_TARGET_DIR with no broker inside must NOT fall back to <workspace>/target.
    let empty_target = root.0.join("empty-target");
    fs::create_dir_all(&empty_target).expect("create empty target");
    assert_eq!(
        resolve_sandbox_broker_binary(&build_exe, &workspace, Some(empty_target.as_os_str()), None),
        None
    );

    // 2. Relative CARGO_TARGET_DIR resolves against workspace_root and canonicalizes.
    fs::create_dir_all(workspace.join("nested")).expect("create nested dir for .. traversal");
    let rel_broker = workspace
        .join("custom-target")
        .join("quick")
        .join(&broker_name);
    fs::create_dir_all(rel_broker.parent().expect("parent")).expect("create rel target dir");
    fs::write(&rel_broker, b"rel").expect("write rel broker");
    let resolved_rel = resolve_sandbox_broker_binary(
        &build_exe,
        &workspace,
        Some(OsStr::new("nested/../custom-target")),
        None,
    )
    .expect("relative CARGO_TARGET_DIR should resolve");
    assert_eq!(
        resolved_rel,
        rel_broker.canonicalize().expect("canonicalize rel broker")
    );

    // 3. CARGO_BUILD_TARGET resolves <target_dir>/<triple>/<profile>/<broker> and does not
    // pick the host <target_dir>/<profile>/<broker>.
    let triple = "aarch64-apple-darwin";
    let triple_broker = workspace
        .join("custom-target")
        .join(triple)
        .join("quick")
        .join(&broker_name);
    fs::create_dir_all(triple_broker.parent().expect("parent")).expect("create triple dir");
    fs::write(&triple_broker, b"triple").expect("write triple broker");
    let resolved_triple = resolve_sandbox_broker_binary(
        &build_exe,
        &workspace,
        Some(OsStr::new("custom-target")),
        Some(OsStr::new(triple)),
    )
    .expect("CARGO_BUILD_TARGET layout should resolve");
    assert_eq!(
        resolved_triple,
        triple_broker
            .canonicalize()
            .expect("canonicalize triple broker")
    );

    // 4. Unset CARGO_TARGET_DIR resolves <workspace>/target/<profile>/<broker> and canonicalizes.
    fs::create_dir_all(workspace.join("sub")).expect("create sub dir for .. traversal");
    let resolved_default =
        resolve_sandbox_broker_binary(&build_exe, &workspace.join("sub").join(".."), None, None)
            .expect("default workspace target should resolve");
    assert_eq!(
        resolved_default,
        stale_broker
            .canonicalize()
            .expect("canonicalize default broker")
    );
    assert!(Path::new(&resolved_default).is_absolute());
}
