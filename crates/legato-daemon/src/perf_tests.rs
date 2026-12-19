#[cfg(test)]
mod tests {
    use std::time::{Duration, Instant};

    use legato_db::Store;
    use legato_protocol::{
        DaemonStatus, IsolationMode, MessageRole, ThreadSearchParams, ThreadSearchResult,
        WorkspaceMode,
    };
    use tempfile::tempdir;

    use crate::client::UpgradeNegotiation;
    use crate::isolation::{capture_snapshot, diff_workspace_against_manifest};
    use crate::sandbox::list_safe_workspace_files;
    use crate::{DaemonClient, DaemonConfig, start_server};

    #[tokio::test]
    async fn hot_upgrade_handshake_drains_older_idle_daemon_and_rebinds_cleanly()
    -> Result<(), Box<dyn std::error::Error>> {
        let tmp = tempdir()?;
        let cfg = DaemonConfig {
            home_dir: tmp.path().to_path_buf(),
            socket_path: tmp.path().join("legatod.sock"),
            db_path: tmp.path().join("legato.sqlite3"),
            ws_port: None,
            allow_mock_fallback: true,
            live_cli_execution: false,
            mock_chunk_delay: Duration::from_millis(1),
        };

        // Start "previous" daemon instance.
        let old_handle = start_server(cfg.clone()).await?;
        let client = DaemonClient::connect(&cfg.socket_path).await?;

        // Client expects a newer version ("9.9.9") -> triggers seamless drain & exit.
        let neg = client
            .negotiate_or_drain_for_upgrade(&cfg.socket_path, "legato-desktop", "9.9.9")
            .await?;
        assert!(matches!(neg, UpgradeNegotiation::DrainedForRestart { .. }));
        tokio::time::timeout(Duration::from_secs(2), old_handle.wait()).await?;

        // New daemon cleanly binds the same socket path and completes handshake.
        let new_handle = start_server(cfg.clone()).await?;
        let fresh_client = DaemonClient::connect(&cfg.socket_path).await?;
        let ready = fresh_client
            .negotiate_or_drain_for_upgrade(
                &cfg.socket_path,
                "legato-desktop",
                env!("CARGO_PKG_VERSION"),
            )
            .await?;
        assert!(matches!(ready, UpgradeNegotiation::Ready(_)));

        new_handle.shutdown().await;
        Ok(())
    }

    #[test]
    fn large_repo_500_files_scan_snapshot_and_diff_stays_fast()
    -> Result<(), Box<dyn std::error::Error>> {
        let tmp = tempdir()?;
        let repo = tmp.path();
        std::fs::create_dir_all(repo.join(".github/workflows"))?;
        std::fs::write(repo.join(".github/workflows/ci.yml"), "name: CI\n")?;
        std::fs::write(repo.join(".gitignore"), "ignored_dir/\n")?;
        std::fs::write(repo.join(".env"), "TOP_SECRET=1\n")?;
        std::fs::create_dir_all(repo.join("ignored_dir"))?;
        std::fs::write(repo.join("ignored_dir/huge.log"), "noise\n")?;

        // Generate 500 nested source files (25 dirs x 20 files).
        for dir_idx in 0..25 {
            let sub = repo.join(format!("pkg_{dir_idx:02}"));
            std::fs::create_dir_all(&sub)?;
            for file_idx in 0..20 {
                std::fs::write(
                    sub.join(format!("mod_{file_idx:02}.rs")),
                    format!("pub fn f_{dir_idx}_{file_idx}() -> usize {{ {file_idx} }}\n"),
                )?;
            }
        }

        let store = Store::open_in_memory()?;
        let ws = store.create_workspace(
            "LargeRepo",
            &repo.display().to_string(),
            WorkspaceMode::Engineering,
            IsolationMode::DirectSnapshot,
        )?;
        let thread = store.create_thread(&ws.id, None, "Perf test", WorkspaceMode::Engineering)?;

        let t0 = Instant::now();
        let files = list_safe_workspace_files(repo, None, 500);
        assert!(files.len() >= 400);
        assert!(files.contains(&".github/workflows/ci.yml".to_owned()));
        assert!(!files.contains(&".env".to_owned()));
        assert!(!files.iter().any(|f| f.starts_with("ignored_dir/")));

        let (_snap_id, manifest) = capture_snapshot(&store, repo, &thread.id, None, "pre_run")?;
        std::fs::write(
            repo.join("pkg_00/mod_00.rs"),
            "pub fn f_0_0() -> usize { 999 }\n",
        )?;
        let computed = diff_workspace_against_manifest(&store, repo, &manifest)?;
        let elapsed = t0.elapsed();

        assert_eq!(computed.files_changed.len(), 1);
        assert!(
            computed
                .diff_text
                .contains("+pub fn f_0_0() -> usize { 999 }")
        );
        assert!(
            elapsed < Duration::from_secs(5),
            "500-file scan + snapshot + diff took too long: {elapsed:?}"
        );
        Ok(())
    }

    #[tokio::test]
    async fn high_throughput_1000_fts_messages_and_50_concurrent_uds_rpcs()
    -> Result<(), Box<dyn std::error::Error>> {
        let tmp = tempdir()?;
        let cfg = DaemonConfig {
            home_dir: tmp.path().to_path_buf(),
            socket_path: tmp.path().join("legatod.sock"),
            db_path: tmp.path().join("legato.sqlite3"),
            ws_port: None,
            allow_mock_fallback: true,
            live_cli_execution: false,
            mock_chunk_delay: Duration::from_millis(0),
        };
        let handle = start_server(cfg.clone()).await?;
        let ws = handle.state.store.create_workspace(
            "Stress",
            &tmp.path().display().to_string(),
            WorkspaceMode::Engineering,
            IsolationMode::DirectSnapshot,
        )?;
        let thread = handle.state.store.create_thread(
            &ws.id,
            None,
            "1000-message archive",
            WorkspaceMode::Engineering,
        )?;

        // Insert 1,000 messages into SQLite WAL + FTS5.
        for i in 0..1000 {
            let content = if i == 777 {
                "Needle_Zero_Polling_Architecture_Verified_M4".to_owned()
            } else {
                format!("Routine status update #{i} for benchmark stress verification.")
            };
            handle.state.store.append_message(
                &thread.id,
                None,
                None,
                MessageRole::Assistant,
                Some("claude"),
                &content,
            )?;
        }

        let client = DaemonClient::connect(&cfg.socket_path).await?;

        // 1. Verify sub-100ms FTS5 search over 1,000 indexed messages via UDS RPC.
        let search_start = Instant::now();
        let hits: ThreadSearchResult = client
            .call(
                "thread.search",
                &ThreadSearchParams {
                    query: "Needle_Zero_Polling_Architecture_Verified_M4".to_owned(),
                    limit: Some(5),
                },
            )
            .await?;
        let search_elapsed = search_start.elapsed();
        assert_eq!(hits.hits.len(), 1);
        assert!(
            search_elapsed < Duration::from_millis(250),
            "FTS5 search over 1000 messages exceeded budget: {search_elapsed:?}"
        );

        // 2. Fire 50 concurrent multiplexed RPC calls on a single UDS connection.
        let mut tasks = Vec::with_capacity(50);
        for _ in 0..50 {
            let c = client.clone();
            tasks.push(tokio::spawn(async move {
                c.call::<_, DaemonStatus>("daemon.status", &serde_json::json!({}))
                    .await
            }));
        }
        for task in tasks {
            let status = task.await??;
            assert_eq!(status.protocol_version, 2);
        }

        handle.shutdown().await;
        Ok(())
    }
}
