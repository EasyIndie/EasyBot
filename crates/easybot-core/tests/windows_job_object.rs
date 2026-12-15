//! #277：Windows Job Object 插件内存上限实测（仅 Windows 运行）
//!
//! 需要环境变量（CI job 设置）：
//! - `EASYBOT_PLUGIN_MEMORY_LIMIT_MB=64`（宿主 Job Object 上限）
//! - `IPC_MOCK_HOG_MB=256`（mock 插件在 INIT 后试图占用的内存）
//!
//! 期望：插件进程被 Job Object 终止（Rust 分配失败 abort）→ 宿主 `child_exited()`/健康 Down。
#![cfg(windows)]

use std::path::PathBuf;
use std::time::Duration;

use easybot_core::plugin::IpcPluginAdapter;
use easybot_core::types::adapter::{AdapterConfig, HealthStatus, PlatformAdapter};

fn mock_plugin_bin() -> PathBuf {
    let mut dir = std::env::current_exe().expect("current_exe");
    dir.pop(); // deps
    if dir.ends_with("deps") {
        dir.pop();
    }
    let candidate = dir.join("ipc-mock-plugin.exe");
    if candidate.exists() {
        return candidate;
    }
    let alt =
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../target/debug/ipc-mock-plugin.exe");
    assert!(
        alt.exists(),
        "缺少 ipc-mock-plugin.exe（先 cargo build -p ipc-mock-plugin）：{}",
        alt.display()
    );
    alt
}

#[tokio::test]
async fn windows_job_object_enforces_plugin_memory_limit() {
    if std::env::var("IPC_MOCK_HOG_MB").is_err()
        || std::env::var("EASYBOT_PLUGIN_MEMORY_LIMIT_MB").is_err()
    {
        eprintln!(
            "skip: 需要设置 EASYBOT_PLUGIN_MEMORY_LIMIT_MB=64 与 IPC_MOCK_HOG_MB=256（CI windows-job-object job）"
        );
        return;
    }
    let config = AdapterConfig {
        enabled: Some(true),
        token: Some("t".into()),
        api_key: None,
        base_url: None,
        extra: serde_json::json!({}),
    };
    let mut adapter = IpcPluginAdapter::new(mock_plugin_bin(), "ipc-mock", "IPC Mock", None);
    // init 可能成功（hog 线程异步分配）或直接失败（分配失败 abort）——两种都满足“超限被拦截”
    let init = adapter.init(config).await;
    if init.is_ok() {
        let mut terminated = false;
        for _ in 0..100 {
            if adapter.child_exited() {
                terminated = true;
                break;
            }
            let report = adapter.health().await;
            if report.status == HealthStatus::Down && !report.connected {
                terminated = true;
                break;
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        assert!(
            terminated,
            "插件进程应被 Job Object 内存上限终止（10s 内未观察到退出/健康 Down）"
        );
    }
}
