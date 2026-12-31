use moon_action::{Action, ActionStatus, InstallDependenciesNode};
use moon_action_context::ActionContext;
use moon_actions::actions::install_dependencies;
use moon_affected::Affected;
use moon_common::{Id, is_ci, path::WorkspaceRelativePathBuf};
use moon_config::PipelineActionSwitch;
use moon_layout_graph::{LayoutGraph, LayoutGraphBuilder};
use moon_test_utils::WorkspaceMocker;
use starbase_sandbox::{Sandbox, create_empty_sandbox};
use starbase_utils::json::{JsonValue, serde_json};
use std::fs;
use std::sync::Arc;

fn create_workspace() -> (Sandbox, WorkspaceMocker) {
    let sandbox = create_empty_sandbox();

    // The tier1 toolchain (inherited by tc-tier2) registers `tc.lock`
    // as its lockfile and `vendor` as its vendor directory
    sandbox.create_file("tc.lock", "v1");

    let mocker = WorkspaceMocker::new(sandbox.path())
        .with_default_projects()
        .with_test_toolchains()
        // Opt-in to the install/dedupe commands returned by tc-tier2
        .update_toolchains_config(|config| {
            config
                .plugins
                .get_mut(&Id::raw("tc-tier2"))
                .unwrap()
                .config
                .insert("testInstallCommands".into(), JsonValue::Bool(true));
        });

    (sandbox, mocker)
}

fn with_plugin_config(ws: WorkspaceMocker, setting: &str, value: JsonValue) -> WorkspaceMocker {
    ws.update_toolchains_config(|config| {
        config
            .plugins
            .get_mut(&Id::raw("tc-tier2"))
            .unwrap()
            .config
            .insert(setting.into(), value.clone());
    })
}

// Have tc-tier2 report whether dependencies are installed, which takes
// precedence over checking for the vendor directory
fn with_plugin_installed(ws: WorkspaceMocker, installed: bool) -> WorkspaceMocker {
    with_plugin_config(ws, "testInstalled", JsonValue::Bool(installed))
}

async fn run_action(ws: &WorkspaceMocker) -> (Action, ActionStatus) {
    run_action_with_context(ws, ActionContext::default()).await
}

async fn run_action_with_context(
    ws: &WorkspaceMocker,
    context: ActionContext,
) -> (Action, ActionStatus) {
    run_toolchain_action(ws, "tc-tier2", context).await
}

async fn run_toolchain_action(
    ws: &WorkspaceMocker,
    toolchain_id: &str,
    context: ActionContext,
) -> (Action, ActionStatus) {
    // Without a layout, the root is probed when the action runs
    run_toolchain_action_with_layout(ws, toolchain_id, context, LayoutGraph::default()).await
}

async fn run_node_action(
    ws: &WorkspaceMocker,
    node: InstallDependenciesNode,
    context: ActionContext,
) -> (Action, ActionStatus) {
    let mut action = Action::default();

    let status = install_dependencies(
        &mut action,
        context.into(),
        ws.mock_app_context().into(),
        ws.mock_workspace_graph().await.into(),
        Arc::new(LayoutGraph::default()),
        &node,
    )
    .await
    .unwrap();

    (action, status)
}

async fn run_toolchain_action_with_layout(
    ws: &WorkspaceMocker,
    toolchain_id: &str,
    context: ActionContext,
    layout_graph: LayoutGraph,
) -> (Action, ActionStatus) {
    let mut action = Action::default();
    let node = InstallDependenciesNode {
        members: None,
        owner_project_id: None,
        project_id: None,
        root: WorkspaceRelativePathBuf::default(),
        toolchain_id: Id::raw(toolchain_id),
    };

    let status = install_dependencies(
        &mut action,
        context.into(),
        ws.mock_app_context().into(),
        ws.mock_workspace_graph().await.into(),
        Arc::new(layout_graph),
        &node,
    )
    .await
    .unwrap();

    (action, status)
}

// With the vendor directory installed, so that only the fingerprint
// decides whether to install, while in CI it always skips the install
fn create_installed_workspace(
    sandbox: &Sandbox,
    toolchain_id: &str,
    settings: Vec<(&str, JsonValue)>,
) -> WorkspaceMocker {
    sandbox.create_file("vendor/dep/manifest", "");

    WorkspaceMocker::new(sandbox.path())
        .with_default_projects()
        .with_test_toolchains()
        .update_toolchains_config(|config| {
            config
                .plugins
                .get_mut(&Id::raw(toolchain_id))
                .unwrap()
                .config
                .insert("testInstallCommands".into(), JsonValue::Bool(true));

            for (key, value) in &settings {
                let (id, setting) = key.split_once('.').unwrap();

                config
                    .plugins
                    .get_mut(&Id::raw(id))
                    .unwrap()
                    .config
                    .insert(setting.into(), value.to_owned());
            }
        })
}

fn installed_status() -> ActionStatus {
    if is_ci() {
        ActionStatus::Skipped
    } else {
        ActionStatus::Passed
    }
}

fn count_execs(action: &Action) -> usize {
    action
        .operations
        .iter()
        .filter(|op| op.meta.is_process_execution())
        .count()
}

mod install_dependencies {
    use super::*;

    #[serial_test::serial]
    #[tokio::test(flavor = "multi_thread")]
    async fn skips_when_disabled_by_config() {
        let (_sandbox, ws) = create_workspace();
        let ws = ws.update_workspace_config(|config| {
            config.pipeline.install_dependencies = false.into();
        });

        let (action, status) = run_action(&ws).await;

        assert_eq!(status, ActionStatus::Skipped);
        assert!(action.operations.is_empty());
    }

    #[serial_test::serial]
    #[tokio::test(flavor = "multi_thread")]
    async fn skips_toolchains_not_enabled_by_config() {
        let (_sandbox, ws) = create_workspace();
        let ws = ws.update_workspace_config(|config| {
            config.pipeline.install_dependencies =
                PipelineActionSwitch::Only(vec![Id::raw("tc-tier3")]);
        });

        let (action, status) = run_action(&ws).await;

        assert_eq!(status, ActionStatus::Skipped);
        assert!(action.operations.is_empty());

        let ws = ws.update_workspace_config(|config| {
            config.pipeline.install_dependencies =
                PipelineActionSwitch::Only(vec![Id::raw("tc-tier2")]);
        });

        let (action, status) = run_action(&ws).await;

        assert_eq!(status, ActionStatus::Passed);
        assert_eq!(count_execs(&action), 1);
    }

    #[serial_test::serial]
    #[tokio::test(flavor = "multi_thread")]
    async fn does_not_dedupe_on_first_install() {
        let (_sandbox, ws) = create_workspace();

        // No vendor directory exists yet, so only the install command must
        // run. Deduping would rewrite a pristine lockfile, since a cold
        // cache always hashes as "changed"
        let (action, status) = run_action(&ws).await;

        assert_eq!(status, ActionStatus::Passed);
        assert_eq!(count_execs(&action), 1);
    }

    // The root's files are probed when the action graph is built, before any
    // action runs, so a vendor directory that another install in the same
    // root (like a runtime's before its package manager's) created during the
    // run doesn't count as installed: it's still a first install, which isn't
    // deduped, and isn't skipped in CI
    #[serial_test::serial]
    #[tokio::test(flavor = "multi_thread")]
    async fn decides_a_first_install_from_before_the_run() {
        let (sandbox, ws) = create_workspace();

        let mut layout_builder = LayoutGraphBuilder::new(
            Arc::new(ws.mock_app_context()),
            Arc::new(ws.mock_workspace_graph().await),
        );
        layout_builder
            .place_workspace([Id::raw("tc-tier2")])
            .await
            .unwrap();
        let layout_graph = layout_builder.build();

        assert_eq!(
            layout_graph
                .find_root(&Id::raw("tc-tier2"), &WorkspaceRelativePathBuf::default())
                .map(|index| layout_graph.root(index).files.vendor_dir.clone()),
            Some(None)
        );

        sandbox.create_file("vendor/dep/manifest", "");

        let (action, status) = run_toolchain_action_with_layout(
            &ws,
            "tc-tier2",
            ActionContext::default(),
            layout_graph,
        )
        .await;

        assert_eq!(status, ActionStatus::Passed);
        assert_eq!(count_execs(&action), 1);
    }

    #[serial_test::serial]
    #[tokio::test(flavor = "multi_thread")]
    async fn dedupes_when_dependencies_already_installed() {
        let (sandbox, ws) = create_workspace();
        sandbox.create_file("vendor/dep/manifest", "");

        let (action, status) = run_action(&ws).await;

        if is_ci() {
            // In CI, an existing vendor directory skips the action entirely
            assert_eq!(status, ActionStatus::Skipped);
            assert_eq!(count_execs(&action), 0);
        } else {
            // Install + dedupe
            assert_eq!(status, ActionStatus::Passed);
            assert_eq!(count_execs(&action), 2);
        }
    }

    #[serial_test::serial]
    #[tokio::test(flavor = "multi_thread")]
    async fn uses_plugin_installed_state_over_missing_vendor_dir() {
        let (_sandbox, ws) = create_workspace();
        let ws = with_plugin_installed(ws, true);

        // No vendor directory exists, but the plugin reports dependencies
        // as installed, so it isn't a first install
        let (action, status) = run_action(&ws).await;

        if is_ci() {
            assert_eq!(status, ActionStatus::Skipped);
            assert_eq!(count_execs(&action), 0);
        } else {
            // Install + dedupe
            assert_eq!(status, ActionStatus::Passed);
            assert_eq!(count_execs(&action), 2);
        }
    }

    #[serial_test::serial]
    #[tokio::test(flavor = "multi_thread")]
    async fn uses_plugin_not_installed_state_over_existing_vendor_dir() {
        let (sandbox, ws) = create_workspace();
        let ws = with_plugin_installed(ws, false);
        sandbox.create_file("vendor/dep/manifest", "");

        // A vendor directory exists, but the plugin reports dependencies as
        // missing, so it's a first install: not deduped, and not skipped in CI
        let (action, status) = run_action(&ws).await;

        assert_eq!(status, ActionStatus::Passed);
        assert_eq!(count_execs(&action), 1);
    }

    #[serial_test::serial]
    #[tokio::test(flavor = "multi_thread")]
    async fn dedupes_on_lockfile_change_after_first_install() {
        let (sandbox, ws) = create_workspace();

        // Cold cache: install only, no dedupe
        let (action, status) = run_action(&ws).await;

        assert_eq!(status, ActionStatus::Passed);
        assert_eq!(count_execs(&action), 1);

        // Simulate the install having populated the vendor directory
        sandbox.create_file("vendor/dep/manifest", "");

        // Nothing changed: nothing to install or dedupe
        let (action, status) = run_action(&ws).await;

        assert_eq!(status, ActionStatus::Skipped);
        assert_eq!(count_execs(&action), 0);

        // Lockfile changed: install and dedupe
        sandbox.create_file("tc.lock", "v2");

        let (action, status) = run_action(&ws).await;

        if is_ci() {
            assert_eq!(status, ActionStatus::Skipped);
            assert_eq!(count_execs(&action), 0);
        } else {
            assert_eq!(status, ActionStatus::Passed);
            assert_eq!(count_execs(&action), 2);
        }
    }

    // An install rewrites the lockfile, like `npm install` after a manifest
    // edit, so the fingerprint from after the install must be stored, or the
    // next run would install again
    #[serial_test::serial]
    #[tokio::test(flavor = "multi_thread")]
    async fn skips_after_install_rewrites_lockfile() {
        let (sandbox, ws) = create_workspace();
        let ws = with_plugin_config(ws, "testInstallWritesLockfile", JsonValue::Bool(true));

        let (action, status) = run_action(&ws).await;

        assert_eq!(status, ActionStatus::Passed);
        assert_eq!(count_execs(&action), 1);
        assert!(
            fs::read_to_string(sandbox.path().join("tc.lock"))
                .unwrap()
                .contains("installed")
        );

        // Simulate the install having populated the vendor directory
        sandbox.create_file("vendor/dep/manifest", "");

        let (action, status) = run_action(&ws).await;

        assert_eq!(status, ActionStatus::Skipped);
        assert_eq!(count_execs(&action), 0);
    }

    #[serial_test::serial]
    #[tokio::test(flavor = "multi_thread")]
    async fn skips_after_dedupe_rewrites_lockfile() {
        let (sandbox, ws) = create_workspace();
        let ws = with_plugin_config(ws, "testDedupeWritesLockfile", JsonValue::Bool(true));
        sandbox.create_file("vendor/dep/manifest", "");

        // Install + dedupe, which rewrites the lockfile (dedupe never runs in CI)
        let (_, status) = run_action(&ws).await;

        assert_eq!(status, installed_status());
        assert_eq!(
            fs::read_to_string(sandbox.path().join("tc.lock"))
                .unwrap()
                .contains("deduped"),
            !is_ci()
        );

        let (action, status) = run_action(&ws).await;

        assert_eq!(status, ActionStatus::Skipped);
        assert_eq!(count_execs(&action), 0);
    }

    // The lockfiles are located before any action runs, so one that the
    // install creates must be located again for the stored fingerprint
    #[serial_test::serial]
    #[tokio::test(flavor = "multi_thread")]
    async fn skips_after_install_creates_lockfile() {
        let (sandbox, ws) = create_workspace();
        let ws = with_plugin_config(ws, "testInstallWritesLockfile", JsonValue::Bool(true));
        fs::remove_file(sandbox.path().join("tc.lock")).unwrap();

        let (action, status) = run_action(&ws).await;

        assert_eq!(status, ActionStatus::Passed);
        assert_eq!(count_execs(&action), 1);
        assert!(sandbox.path().join("tc.lock").exists());

        sandbox.create_file("vendor/dep/manifest", "");

        let (action, status) = run_action(&ws).await;

        assert_eq!(status, ActionStatus::Skipped);
        assert_eq!(count_execs(&action), 0);
    }

    // A process that started before the install rewrote the lockfile, and
    // waited on its lock, checks the fingerprint from before the install
    #[serial_test::serial]
    #[tokio::test(flavor = "multi_thread")]
    async fn stores_the_fingerprint_from_before_the_install_too() {
        let (sandbox, ws) = create_workspace();
        let ws = with_plugin_config(ws, "testInstallWritesLockfile", JsonValue::Bool(true));

        let (_, status) = run_action(&ws).await;

        assert_eq!(status, ActionStatus::Passed);

        sandbox.create_file("vendor/dep/manifest", "");
        sandbox.create_file("tc.lock", "v1");

        let (action, status) = run_action(&ws).await;

        assert_eq!(status, ActionStatus::Skipped);
        assert_eq!(count_execs(&action), 0);
    }

    // More than one lockfile can exist, like one that another package manager
    // left behind, and a change to any of them must install again
    #[serial_test::serial]
    #[tokio::test(flavor = "multi_thread")]
    async fn installs_when_any_lockfile_changes() {
        let sandbox = create_empty_sandbox();
        sandbox.create_file("tc.lock", "v1");
        sandbox.create_file("tc.extra.lock", "v1");
        sandbox.create_file("vendor/dep/manifest", "");

        let ws = WorkspaceMocker::new(sandbox.path())
            .with_default_projects()
            .with_test_toolchains()
            .update_toolchains_config(|config| {
                let plugin = config.plugins.get_mut(&Id::raw("tc-tier2")).unwrap();

                plugin
                    .config
                    .insert("testInstallCommands".into(), JsonValue::Bool(true));
                plugin.config.insert(
                    "testLockFileNames".into(),
                    serde_json::json!(["tc.lock", "tc.extra.lock"]),
                );
            });

        run_action(&ws).await;

        // Nothing changed
        let (_, status) = run_action(&ws).await;

        assert_eq!(status, ActionStatus::Skipped);

        // Only the lockfile that isn't first changed
        sandbox.create_file("tc.extra.lock", "v2");

        let (_, status) = run_action(&ws).await;

        assert_eq!(
            status,
            if is_ci() {
                ActionStatus::Skipped
            } else {
                ActionStatus::Passed
            }
        );
    }

    // Like the package manager's arguments for JavaScript
    #[serial_test::serial]
    #[tokio::test(flavor = "multi_thread")]
    async fn installs_when_a_required_toolchains_config_changes() {
        let sandbox = create_empty_sandbox();
        sandbox.create_file("tc.lock", "v1");

        let mut statuses = vec![];

        for args in ["a", "a", "b"] {
            let ws = create_installed_workspace(
                &sandbox,
                "tc-tier2-reqs",
                vec![("tc-tier3.installArgs", serde_json::json!([args]))],
            );

            let (_, status) =
                run_toolchain_action(&ws, "tc-tier2-reqs", ActionContext::default()).await;

            statuses.push(status);
        }

        assert_eq!(
            statuses,
            [
                installed_status(),
                ActionStatus::Skipped,
                installed_status()
            ]
        );
    }

    // Like `.npmrc`, `bunfig.toml`, or `.cargo/config.toml`, but only those
    // the globs match from the root
    #[serial_test::serial]
    #[tokio::test(flavor = "multi_thread")]
    async fn installs_when_a_config_file_changes() {
        let sandbox = create_empty_sandbox();
        sandbox.create_file("tc.lock", "v1");
        sandbox.create_file("tc.config", "a");
        sandbox.create_file("extra.tcrc", "a");
        sandbox.create_file(".tc/config.toml", "a");
        sandbox.create_file("nested/tc.config", "a");

        let ws = create_installed_workspace(
            &sandbox,
            "tc-tier2",
            vec![(
                "tc-tier2.testConfigFileGlobs",
                serde_json::json!(["tc.config", "*.tcrc", ".tc/*.toml"]),
            )],
        );

        let mut statuses = vec![];

        for (file, content) in [
            ("tc.config", "a"),
            ("tc.config", "a"),
            ("nested/tc.config", "b"),
            ("extra.tcrc", "b"),
            (".tc/config.toml", "b"),
        ] {
            sandbox.create_file(file, content);

            let (_, status) = run_action(&ws).await;

            statuses.push(status);
        }

        assert_eq!(
            statuses,
            [
                installed_status(),
                ActionStatus::Skipped,
                ActionStatus::Skipped,
                installed_status(),
                installed_status()
            ]
        );
    }

    // Like a local path or a Git repository, which have no version
    #[serial_test::serial]
    #[tokio::test(flavor = "multi_thread")]
    async fn installs_when_a_dependency_without_a_version_changes() {
        let sandbox = create_empty_sandbox();
        sandbox.create_file("tc.lock", "v1");

        let ws = create_installed_workspace(&sandbox, "tc-tier2", vec![]);

        // Manifests are only parsed when they changed
        let context = || ActionContext {
            changed_files: [WorkspaceRelativePathBuf::from("tc.cfg")]
                .into_iter()
                .collect(),
            ..Default::default()
        };

        let mut statuses = vec![];

        for (left, right) in [
            ("path:../left2", "url:https://host/right.git"),
            ("path:../left2", "url:https://host/right.git"),
            ("path:../left", "url:https://host/right.git"),
            ("path:../left", "url:https://host/right2.git"),
        ] {
            sandbox.create_file("tc.cfg", format!("dep left {left}\ndep right {right}\n"));

            let (_, status) = run_action_with_context(&ws, context()).await;

            statuses.push(status);
        }

        assert_eq!(
            statuses,
            [
                installed_status(),
                ActionStatus::Skipped,
                installed_status(),
                installed_status()
            ]
        );
    }

    mod affected {
        use super::*;

        fn create_affected_context() -> ActionContext {
            ActionContext {
                affected: Some(Affected::default()),
                ..Default::default()
            }
        }

        #[serial_test::serial]
        #[tokio::test(flavor = "multi_thread")]
        async fn installs_when_dependencies_missing() {
            let (_sandbox, ws) = create_workspace();

            // A fresh clone or worktree has no vendor directory, so the
            // tasks would fail without an install, even in affected mode
            let (action, status) = run_action_with_context(&ws, create_affected_context()).await;

            assert_eq!(status, ActionStatus::Passed);
            assert_eq!(count_execs(&action), 1);
        }

        #[serial_test::serial]
        #[tokio::test(flavor = "multi_thread")]
        async fn skips_when_dependencies_installed() {
            let (sandbox, ws) = create_workspace();
            sandbox.create_file("vendor/dep/manifest", "");

            let (action, status) = run_action_with_context(&ws, create_affected_context()).await;

            assert_eq!(status, ActionStatus::Skipped);
            assert_eq!(count_execs(&action), 0);
        }

        #[serial_test::serial]
        #[tokio::test(flavor = "multi_thread")]
        async fn skips_when_plugin_reports_installed() {
            let (_sandbox, ws) = create_workspace();
            let ws = with_plugin_installed(ws, true);

            // No vendor directory exists, but the plugin reports
            // dependencies as installed
            let (action, status) = run_action_with_context(&ws, create_affected_context()).await;

            assert_eq!(status, ActionStatus::Skipped);
            assert_eq!(count_execs(&action), 0);
        }

        #[serial_test::serial]
        #[tokio::test(flavor = "multi_thread")]
        async fn installs_when_plugin_reports_not_installed() {
            let (sandbox, ws) = create_workspace();
            let ws = with_plugin_installed(ws, false);
            sandbox.create_file("vendor/dep/manifest", "");

            // A vendor directory exists, but the plugin reports
            // dependencies as missing
            let (action, status) = run_action_with_context(&ws, create_affected_context()).await;

            assert_eq!(status, ActionStatus::Passed);
            assert_eq!(count_execs(&action), 1);
        }

        #[serial_test::serial]
        #[tokio::test(flavor = "multi_thread")]
        async fn skips_when_dependencies_installed_and_lockfile_changed() {
            let (sandbox, ws) = create_workspace();

            // Install for the first time
            let (_, status) = run_action_with_context(&ws, create_affected_context()).await;

            assert_eq!(status, ActionStatus::Passed);

            // Simulate the install having populated the vendor directory,
            // and the lockfile changing afterwards
            sandbox.create_file("vendor/dep/manifest", "");
            sandbox.create_file("tc.lock", "v2");

            let (action, status) = run_action_with_context(&ws, create_affected_context()).await;

            assert_eq!(status, ActionStatus::Skipped);
            assert_eq!(count_execs(&action), 0);
        }
    }

    // Committed manifest edits and shallow checkouts have an empty
    // `changed_files` list, so manifests must still be hashed even when the
    // root lockfile didn't change (e.g. pnpm `gitBranchLockfile: true`), and
    // per-manifest dependencies must be distinguished across workspace members.
    #[serial_test::serial]
    #[tokio::test(flavor = "multi_thread")]
    async fn installs_when_manifest_changes_without_changed_files() {
        let sandbox = create_empty_sandbox();
        sandbox.create_file("tc.lock", "v1");
        sandbox.create_file("tc.cfg", "dep b ^1.0.0\n");
        sandbox.create_file("packages/a/tc.cfg", "name a\n");
        sandbox.create_file("packages/b/tc.cfg", "name b\n");

        let ws = create_installed_workspace(&sandbox, "tc-tier2", vec![]);
        let workspace_node = || InstallDependenciesNode {
            members: Some(vec!["packages/*".into()]),
            owner_project_id: None,
            project_id: None,
            root: WorkspaceRelativePathBuf::default(),
            toolchain_id: Id::raw("tc-tier2"),
        };

        // Initial install with empty `changed_files`
        let (_, status) = run_node_action(&ws, workspace_node(), ActionContext::default()).await;
        assert_eq!(status, installed_status());

        // Repeat with unchanged manifests and lockfile: skips
        let (_, status) = run_node_action(&ws, workspace_node(), ActionContext::default()).await;
        assert_eq!(status, ActionStatus::Skipped);

        // Add `dep b ^1.0.0` to member `packages/a` (already present in root
        // `tc.cfg`) without updating `tc.lock` or passing `changed_files`
        sandbox.create_file("packages/a/tc.cfg", "name a\ndep b ^1.0.0\n");

        let (_, status) = run_node_action(&ws, workspace_node(), ActionContext::default()).await;
        assert_eq!(status, installed_status());

        // Repeat after installing the edited member manifest: skips
        let (_, status) = run_node_action(&ws, workspace_node(), ActionContext::default()).await;
        assert_eq!(status, ActionStatus::Skipped);

        // Edit root manifest dependency with empty `changed_files`: installs
        sandbox.create_file("tc.cfg", "dep b ^2.0.0\n");

        let (_, status) = run_node_action(&ws, workspace_node(), ActionContext::default()).await;
        assert_eq!(status, installed_status());
    }

    // Unchanged manifests reuse their cached parsed dependencies without
    // calling `parse_manifest` again, and non-dependency manifest edits do not
    // trigger a redundant install.
    #[serial_test::serial]
    #[tokio::test(flavor = "multi_thread")]
    async fn skips_non_dependency_manifest_edits_and_caches_parsed_manifests() {
        let sandbox = create_empty_sandbox();
        sandbox.create_file("tc.lock", "v1");
        sandbox.create_file("tc.cfg", "name root\ndep a ^1.0.0\n");

        let ws = create_installed_workspace(
            &sandbox,
            "tc-tier2",
            vec![("tc-tier2.testRecordInputs", JsonValue::Bool(true))],
        );
        let parse_dir = sandbox
            .path()
            .join(".moon/cache/tcInputs/tc-tier2/parse_manifest");

        // First run parses the manifest and installs
        let (_, status) = run_action(&ws).await;
        assert_eq!(status, installed_status());

        if is_ci() {
            return;
        }

        assert!(parse_dir.exists());
        fs::remove_dir_all(&parse_dir).unwrap();

        // Second run with unchanged manifest skips without re-parsing
        let (_, status) = run_action(&ws).await;
        assert_eq!(status, ActionStatus::Skipped);
        assert!(!parse_dir.exists());

        // Non-dependency manifest edit re-parses, sees identical dependencies,
        // and still skips install
        sandbox.create_file("tc.cfg", "name root-renamed\ndep a ^1.0.0\n");

        let (_, status) = run_action(&ws).await;
        assert_eq!(status, ActionStatus::Skipped);
        assert!(parse_dir.exists());
    }

    // Switching from branch A -> branch B -> branch A must install again when
    // returning to A, even though A's fingerprint was previously stored.
    #[serial_test::serial]
    #[tokio::test(flavor = "multi_thread")]
    async fn installs_when_switching_back_to_previous_lockfile() {
        let sandbox = create_empty_sandbox();
        sandbox.create_file("tc.lock", "branch-a");

        let ws = create_installed_workspace(&sandbox, "tc-tier2", vec![]);

        let mut statuses = vec![];

        for lockfile in ["branch-a", "branch-a", "branch-b", "branch-a", "branch-a"] {
            sandbox.create_file("tc.lock", lockfile);

            let (_, status) = run_action(&ws).await;
            statuses.push(status);
        }

        assert_eq!(
            statuses,
            [
                installed_status(),
                ActionStatus::Skipped,
                installed_status(),
                installed_status(),
                ActionStatus::Skipped,
            ]
        );
    }

    // Pre-install and post-install fingerprints both match the latest install
    // on the same branch, but switching to another branch and back invalidates
    // both and installs again.
    #[serial_test::serial]
    #[tokio::test(flavor = "multi_thread")]
    async fn installs_when_switching_back_after_lockfile_rewrite() {
        let (sandbox, ws) = create_workspace();
        let ws = with_plugin_config(ws, "testInstallWritesLockfile", JsonValue::Bool(true));

        // Branch A initial install (rewrites `tc.lock` -> post-install state)
        let (_, status) = run_action(&ws).await;
        assert_eq!(status, ActionStatus::Passed);

        sandbox.create_file("vendor/dep/manifest", "");

        // Same branch post-install fingerprint skips
        let (_, status) = run_action(&ws).await;
        assert_eq!(status, ActionStatus::Skipped);

        // Same branch pre-install fingerprint also skips (for waiting processes)
        sandbox.create_file("tc.lock", "v1");
        let (_, status) = run_action(&ws).await;
        assert_eq!(status, ActionStatus::Skipped);

        // Switch to branch B: installs and rewrites `tc.lock`
        sandbox.create_file("tc.lock", "v2");
        let (_, status) = run_action(&ws).await;
        assert_eq!(status, installed_status());

        // Switch back to branch A (`v1`): must install again
        sandbox.create_file("tc.lock", "v1");
        let (_, status) = run_action(&ws).await;
        assert_eq!(status, installed_status());
    }

    // Independent roots track their last installed fingerprint separately:
    // installing or switching in root B must not invalidate root A.
    #[serial_test::serial]
    #[tokio::test(flavor = "multi_thread")]
    async fn tracks_last_installed_fingerprint_independently_per_root() {
        let sandbox = create_empty_sandbox();
        sandbox.create_file("packages/a/tc.lock", "a-v1");
        sandbox.create_file("packages/a/vendor/dep/manifest", "");
        sandbox.create_file("packages/b/tc.lock", "b-v1");
        sandbox.create_file("packages/b/vendor/dep/manifest", "");

        let ws = create_installed_workspace(&sandbox, "tc-tier2", vec![]);

        let node_for = |root: &str| InstallDependenciesNode {
            members: None,
            owner_project_id: None,
            project_id: None,
            root: WorkspaceRelativePathBuf::from(root),
            toolchain_id: Id::raw("tc-tier2"),
        };

        // Install both roots initially
        let (_, status) =
            run_node_action(&ws, node_for("packages/a"), ActionContext::default()).await;
        assert_eq!(status, installed_status());

        let (_, status) =
            run_node_action(&ws, node_for("packages/b"), ActionContext::default()).await;
        assert_eq!(status, installed_status());

        // Root A skips
        let (_, status) =
            run_node_action(&ws, node_for("packages/a"), ActionContext::default()).await;
        assert_eq!(status, ActionStatus::Skipped);

        // Change root B and install
        sandbox.create_file("packages/b/tc.lock", "b-v2");
        let (_, status) =
            run_node_action(&ws, node_for("packages/b"), ActionContext::default()).await;
        assert_eq!(status, installed_status());

        // Root A is still unaffected and skips
        let (_, status) =
            run_node_action(&ws, node_for("packages/a"), ActionContext::default()).await;
        assert_eq!(status, ActionStatus::Skipped);

        // Switch root B back to b-v1: root B installs, root A still skips
        sandbox.create_file("packages/b/tc.lock", "b-v1");
        let (_, status) =
            run_node_action(&ws, node_for("packages/b"), ActionContext::default()).await;
        assert_eq!(status, installed_status());

        let (_, status) =
            run_node_action(&ws, node_for("packages/a"), ActionContext::default()).await;
        assert_eq!(status, ActionStatus::Skipped);
    }

    // Corrupted or incompatible state files in cache must degrade safely by
    // running install once and rewriting clean state, never panicking.
    #[serial_test::serial]
    #[tokio::test(flavor = "multi_thread")]
    async fn recovers_from_corrupted_install_state() {
        let sandbox = create_empty_sandbox();
        sandbox.create_file("tc.lock", "v1");

        let ws = create_installed_workspace(&sandbox, "tc-tier2", vec![]);

        let (_, status) = run_action(&ws).await;
        assert_eq!(status, installed_status());

        let (_, status) = run_action(&ws).await;
        assert_eq!(status, ActionStatus::Skipped);

        // Write an incompatible state schema directly into objects storage
        let app_context = ws.mock_app_context();
        app_context
            .cache_engine
            .objects_storage
            .save_state(
                "InstallDependencies:tc-tier2",
                &serde_json::json!({ "lastHashes": 123 }),
            )
            .await
            .unwrap();

        // Degrades safely by running install once, then skips again
        let (_, status) = run_action(&ws).await;
        assert_eq!(status, installed_status());

        let (_, status) = run_action(&ws).await;
        assert_eq!(status, ActionStatus::Skipped);
    }
}
