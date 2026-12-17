// Integration tests: spin up a real daemon server over a platform-specific
// transport, connect a client, and exercise every RPC method.

use moon_daemon_client::DaemonClient;
use moon_daemon_server::*;
use moon_daemon_utils::endpoint::*;
use moon_daemon_utils::lock::DaemonLock;
use moon_test_utils::{WorkspaceGraph, WorkspaceMocker};
use starbase_sandbox::create_empty_sandbox;
use starbase_utils::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::{RwLock, broadcast};

pub fn build_daemon_service(
    workspace_root: PathBuf,
    endpoint: String,
    pid: u32,
    shutdown_tx: broadcast::Sender<()>,
) -> DaemonService {
    let mocker = WorkspaceMocker::new(workspace_root);

    DaemonService::new(
        Arc::new(RwLock::new(DaemonState {
            app_context: Arc::new(mocker.mock_app_context()),
            workspace_graph: Arc::new(WorkspaceGraph::default()),
        })),
        endpoint,
        pid,
        shutdown_tx,
    )
}

/// When another daemon already owns the workspace (holds the ownership lock),
/// a second server must defer to it and exit cleanly without binding, rather
/// than racing for the endpoint.
#[tokio::test]
async fn test_server_defers_when_ownership_lock_held() {
    let sandbox = create_empty_sandbox();
    let daemon_dir = sandbox.path().join("daemon");
    let workspace_root = sandbox.path().to_path_buf();

    fs::create_dir_all(&daemon_dir).unwrap();

    // Simulate another daemon owning the workspace by holding its lock.
    let _owner = DaemonLock::try_acquire(&get_lock_path(&daemon_dir))
        .unwrap()
        .expect("lock should be free");

    let mocker = WorkspaceMocker::new(workspace_root);
    let mut app_context = mocker.mock_app_context();
    app_context.daemon_dir = daemon_dir.clone();

    let result = start_daemon_server(
        DaemonState {
            app_context: Arc::new(app_context),
            workspace_graph: Arc::new(WorkspaceGraph::default()),
        },
        vec![],
    )
    .await;

    // Deferred cleanly, and never bound (no socket, no state file written).
    assert!(result.is_ok());
    assert!(!get_sock_path(&daemon_dir).exists());
    assert!(read_state(&daemon_dir).is_none());
}

async fn start_test_server(daemon_dir: &Path, workspace_root: &Path) -> broadcast::Sender<()> {
    let endpoint = get_endpoint(daemon_dir);
    let pid = std::process::id();

    let (shutdown_tx, mut shutdown_rx) = broadcast::channel::<()>(1);

    let shutdown_signal = async move {
        let _ = shutdown_rx.recv().await;
    };

    let service = build_daemon_service(
        workspace_root.to_owned(),
        endpoint.clone(),
        pid,
        shutdown_tx.clone(),
    );

    tokio::spawn(async move {
        serve(&endpoint, service, shutdown_signal).await.unwrap();
    });

    // Give the server a moment to bind.
    tokio::time::sleep(Duration::from_millis(100)).await;

    shutdown_tx
}

#[tokio::test]
async fn automatic_sweeps_are_shared_but_explicit_cleanup_is_immediate() {
    let sandbox = create_empty_sandbox();
    let daemon_dir = sandbox.path().join("daemon");
    let workspace_root = sandbox.path().to_path_buf();

    fs::create_dir_all(&daemon_dir).unwrap();

    let shutdown_tx = start_test_server(&daemon_dir, &workspace_root).await;
    let mut client = DaemonClient::connect(&daemon_dir).await.unwrap();

    client.clean_cache_after_run("7 days".into()).await.unwrap();

    let stale = workspace_root.join(".moon/cache/states/old.json");
    let then = std::time::SystemTime::now() - Duration::from_secs(14 * 86400);
    std::fs::write(&stale, "old").unwrap();
    std::fs::File::options()
        .write(true)
        .open(&stale)
        .unwrap()
        .set_times(
            std::fs::FileTimes::new()
                .set_accessed(then)
                .set_modified(then),
        )
        .unwrap();

    // Neither a second pipeline nor a lock-only request sweeps states.
    client.clean_cache_after_run("7 days".into()).await.unwrap();
    let response = client.clean_cache("7 days".into(), false).await.unwrap();
    assert_eq!(response.files_deleted, 0);
    assert_eq!(response.bytes_saved, 0);
    assert!(stale.exists());

    let response = client.clean_cache("7 days".into(), true).await.unwrap();
    assert_eq!(response.files_deleted, 1);
    assert_eq!(response.bytes_saved, 3);
    assert!(!stale.exists());

    let _ = shutdown_tx.send(());
}

#[cfg(unix)]
mod unix_rpc {
    use super::*;

    #[tokio::test]
    async fn test_status_rpc() {
        let sandbox = create_empty_sandbox();
        let daemon_dir = sandbox.path().join("daemon");
        let workspace_root = sandbox.path().to_path_buf();

        fs::create_dir_all(&daemon_dir).unwrap();

        let shutdown_tx = start_test_server(&daemon_dir, &workspace_root).await;
        let mut client = DaemonClient::connect(&daemon_dir).await.unwrap();

        let status = client.status().await.unwrap();

        assert!(status.running);
        assert_eq!(status.pid, std::process::id());
        assert_eq!(status.moon_version, "0.0.1");
        assert_eq!(status.protocol_version, moon_daemon_proto::PROTOCOL_VERSION);
        assert_eq!(status.workspace_root, workspace_root.to_string_lossy());
        assert!(status.uptime_secs < 5); // should be nearly instant

        let _ = shutdown_tx.send(());
    }

    #[tokio::test]
    async fn test_start_rpc_returns_already_running() {
        let sandbox = create_empty_sandbox();
        let daemon_dir = sandbox.path().join("daemon");
        let workspace_root = sandbox.path().to_path_buf();

        fs::create_dir_all(&daemon_dir).unwrap();

        let shutdown_tx = start_test_server(&daemon_dir, &workspace_root).await;
        let mut client = DaemonClient::connect(&daemon_dir).await.unwrap();

        let response = client
            .start(workspace_root.to_string_lossy().to_string())
            .await
            .unwrap();

        assert!(response.already_running);
        assert_eq!(response.pid, std::process::id());
        assert!(!response.endpoint.is_empty());

        let _ = shutdown_tx.send(());
    }

    #[tokio::test]
    async fn test_stop_rpc() {
        let sandbox = create_empty_sandbox();
        let daemon_dir = sandbox.path().join("daemon");
        let workspace_root = sandbox.path().to_path_buf();

        fs::create_dir_all(&daemon_dir).unwrap();

        let _shutdown_tx = start_test_server(&daemon_dir, &workspace_root).await;
        let mut client = DaemonClient::connect(&daemon_dir).await.unwrap();

        let response = client.stop().await.unwrap();

        assert!(response.stopped);
    }

    #[tokio::test]
    async fn test_status_after_multiple_calls() {
        let sandbox = create_empty_sandbox();
        let daemon_dir = sandbox.path().join("daemon");
        let workspace_root = sandbox.path().to_path_buf();

        fs::create_dir_all(&daemon_dir).unwrap();

        let shutdown_tx = start_test_server(&daemon_dir, &workspace_root).await;
        let mut client = DaemonClient::connect(&daemon_dir).await.unwrap();

        // Multiple status calls should all succeed.
        for _ in 0..3 {
            let status = client.status().await.unwrap();
            assert!(status.running);
        }

        let _ = shutdown_tx.send(());
    }

    #[tokio::test]
    async fn test_send_webhook_rpc_acks_without_waiting_for_delivery() {
        let sandbox = create_empty_sandbox();
        let daemon_dir = sandbox.path().join("daemon");
        let workspace_root = sandbox.path().to_path_buf();

        fs::create_dir_all(&daemon_dir).unwrap();

        let shutdown_tx = start_test_server(&daemon_dir, &workspace_root).await;
        let mut client = DaemonClient::connect(&daemon_dir).await.unwrap();

        // The URL is unreachable, so an inline delivery would fail the RPC.
        // Since delivery is spawned in the background, the call still acks.
        let response = client
            .send_webhook("http://127.0.0.1:1/webhook".into(), "{}".into())
            .await
            .unwrap();

        assert!(response.success);

        let _ = shutdown_tx.send(());
    }

    #[tokio::test]
    async fn test_connect_to_nonexistent_socket_fails() {
        let sandbox = create_empty_sandbox();
        let daemon_dir = sandbox.path().join("daemon");

        fs::create_dir_all(&daemon_dir).unwrap();

        let result = DaemonClient::connect(&daemon_dir).await;

        assert!(result.is_err());
    }

    #[tokio::test]
    async fn test_start_server_returns_bind_error() {
        let sandbox = create_empty_sandbox();
        let daemon_dir = sandbox.path().join("x".repeat(128));
        let workspace_root = sandbox.path().to_path_buf();

        fs::create_dir_all(&daemon_dir).unwrap();

        let mocker = WorkspaceMocker::new(workspace_root);
        let mut app_context = mocker.mock_app_context();

        app_context.daemon_dir = daemon_dir;

        let result = start_daemon_server(
            DaemonState {
                app_context: Arc::new(app_context),
                workspace_graph: Arc::new(WorkspaceGraph::default()),
            },
            vec![],
        )
        .await;

        assert!(result.is_err());
    }
}

#[cfg(windows)]
mod windows_rpc {
    use super::*;

    #[tokio::test]
    async fn test_status_rpc() {
        let sandbox = create_empty_sandbox();
        let daemon_dir = sandbox.path().join("daemon");
        let workspace_root = sandbox.path().to_path_buf();

        fs::create_dir_all(&daemon_dir).unwrap();

        let shutdown_tx = start_test_server(&daemon_dir, &workspace_root).await;
        let mut client = DaemonClient::connect(&daemon_dir).await.unwrap();

        let status = client.status().await.unwrap();

        assert!(status.running);
        assert_eq!(status.pid, std::process::id());
        assert_eq!(status.moon_version, "0.0.1");
        assert_eq!(status.protocol_version, moon_daemon_proto::PROTOCOL_VERSION);
        assert_eq!(status.workspace_root, workspace_root.to_string_lossy());
        assert!(status.uptime_secs < 5);

        let _ = shutdown_tx.send(());
    }

    #[tokio::test]
    async fn test_start_rpc_returns_already_running() {
        let sandbox = create_empty_sandbox();
        let daemon_dir = sandbox.path().join("daemon");
        let workspace_root = sandbox.path().to_path_buf();

        fs::create_dir_all(&daemon_dir).unwrap();

        let shutdown_tx = start_test_server(&daemon_dir, &workspace_root).await;
        let mut client = DaemonClient::connect(&daemon_dir).await.unwrap();

        let response = client
            .start(workspace_root.to_string_lossy().to_string())
            .await
            .unwrap();

        assert!(response.already_running);
        assert_eq!(response.pid, std::process::id());
        assert!(!response.endpoint.is_empty());

        let _ = shutdown_tx.send(());
    }

    #[tokio::test]
    async fn test_stop_rpc() {
        let sandbox = create_empty_sandbox();
        let daemon_dir = sandbox.path().join("daemon");
        let workspace_root = sandbox.path().to_path_buf();

        fs::create_dir_all(&daemon_dir).unwrap();

        let _shutdown_tx = start_test_server(&daemon_dir, &workspace_root).await;
        let mut client = DaemonClient::connect(&daemon_dir).await.unwrap();

        let response = client.stop().await.unwrap();

        assert!(response.stopped);
    }

    #[tokio::test]
    async fn test_status_after_multiple_calls() {
        let sandbox = create_empty_sandbox();
        let daemon_dir = sandbox.path().join("daemon");
        let workspace_root = sandbox.path().to_path_buf();

        fs::create_dir_all(&daemon_dir).unwrap();

        let shutdown_tx = start_test_server(&daemon_dir, &workspace_root).await;
        let mut client = DaemonClient::connect(&daemon_dir).await.unwrap();

        // Multiple status calls should all succeed.
        for _ in 0..3 {
            let status = client.status().await.unwrap();
            assert!(status.running);
        }

        let _ = shutdown_tx.send(());
    }

    #[tokio::test]
    async fn test_send_webhook_rpc_acks_without_waiting_for_delivery() {
        let sandbox = create_empty_sandbox();
        let daemon_dir = sandbox.path().join("daemon");
        let workspace_root = sandbox.path().to_path_buf();

        fs::create_dir_all(&daemon_dir).unwrap();

        let shutdown_tx = start_test_server(&daemon_dir, &workspace_root).await;
        let mut client = DaemonClient::connect(&daemon_dir).await.unwrap();

        // The URL is unreachable, so an inline delivery would fail the RPC.
        // Since delivery is spawned in the background, the call still acks.
        let response = client
            .send_webhook("http://127.0.0.1:1/webhook".into(), "{}".into())
            .await
            .unwrap();

        assert!(response.success);

        let _ = shutdown_tx.send(());
    }

    #[tokio::test]
    async fn test_connect_to_nonexistent_pipe_fails() {
        let sandbox = create_empty_sandbox();
        let daemon_dir = sandbox.path().join("daemon");

        fs::create_dir_all(&daemon_dir).unwrap();

        let result = DaemonClient::connect(&daemon_dir).await;

        assert!(result.is_err());
    }
}
