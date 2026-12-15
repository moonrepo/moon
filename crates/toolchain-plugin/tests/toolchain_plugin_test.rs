use moon_common::Id;
use moon_pdk_api::{
    DefineRequirementsInput, ExtendTaskCommandInput, HashTaskContentsInput,
    InitializeToolchainInput, LocateDependenciesRootInput, LocateDependenciesRootsInput,
    RequirementPhase, ToolchainRequirement, UnresolvedVersionSpec,
};
use moon_test_utils::WorkspaceMocker;
use moon_toolchain::{DependenciesWorkspace, DependenciesWorkspaceRole};
use moon_toolchain_plugin::normalize_member_globs;
use starbase_sandbox::{Sandbox, create_empty_sandbox};
use std::fs;
use std::path::PathBuf;

fn create_workspace() -> (Sandbox, WorkspaceMocker) {
    let sandbox = create_empty_sandbox();
    let mocker = WorkspaceMocker::new(sandbox.path()).with_test_toolchains();

    (sandbox, mocker)
}

// A working directory named `in` triggers the dependencies workspace
// branch within the `tc-tier2` test plugin
fn create_deps_workspace() -> (Sandbox, WorkspaceMocker) {
    let sandbox = create_empty_sandbox();
    let root = sandbox.path().join("in");

    fs::create_dir_all(&root).unwrap();

    let mocker = WorkspaceMocker::new(&root).with_test_toolchains();

    (sandbox, mocker)
}

mod toolchain_plugin {
    use super::*;

    mod register_toolchain {
        use super::*;

        #[tokio::test(flavor = "multi_thread")]
        async fn passes_the_workspace_config() {
            let sandbox = create_empty_sandbox();
            let mocker = WorkspaceMocker::new(sandbox.path())
                .with_test_toolchains()
                .update_toolchains_config(|config| {
                    config
                        .plugins
                        .get_mut(&Id::raw("tc-tier1"))
                        .unwrap()
                        .config
                        .insert("testDescription".into(), serde_json::json!("configured"));
                });
            let registry = mocker.mock_toolchain_registry();
            let toolchain = registry.load("tc-tier1").await.unwrap();

            assert_eq!(
                toolchain.metadata.description.as_deref(),
                Some("configured")
            );
        }
    }

    mod detect_task_usage {
        use super::*;

        // The `tc-tier3-tool` test toolchain's executable is `tc-tool`
        async fn detects(command: &str) -> bool {
            let sandbox = create_empty_sandbox();
            let registry = WorkspaceMocker::new(sandbox.path())
                .with_test_toolchains()
                .update_toolchains_config(|config| {
                    config.plugins.entry(Id::raw("tc-tier3-tool")).or_default();
                })
                .mock_toolchain_registry();
            let toolchain = registry.load("tc-tier3-tool").await.unwrap();

            toolchain.detect_task_usage(&command.to_owned()).unwrap()
        }

        #[tokio::test(flavor = "multi_thread")]
        async fn matches_exe_names() {
            assert!(detects("tc-tool").await);
            assert!(!detects("tc").await);
            assert!(!detects("tc-tool-extra").await);
        }

        #[tokio::test(flavor = "multi_thread")]
        async fn matches_versioned_binaries() {
            for command in ["tc-tool-1", "tc-tool-1.2", "tc-tool-1.2.3"] {
                assert!(detects(command).await, "{command}");
            }

            for command in ["tc-tool-", "tc-tool-.1", "tc-tool-1a", "tc-1.2"] {
                assert!(!detects(command).await, "{command}");
            }
        }

        #[tokio::test(flavor = "multi_thread")]
        async fn matches_relative_paths_by_file_name() {
            for command in [
                "bin/tc-tool",
                "./bin/tc-tool",
                "../tc-tool",
                "bin\\tc-tool",
                "./bin/tc-tool-1.2",
            ] {
                assert!(detects(command).await, "{command}");
            }

            for command in ["bin/other", "bin/", "tc-tool/other"] {
                assert!(!detects(command).await, "{command}");
            }
        }

        #[tokio::test(flavor = "multi_thread")]
        async fn doesnt_match_absolute_paths() {
            for command in ["/usr/bin/tc-tool", "\\bin\\tc-tool"] {
                assert!(!detects(command).await, "{command}");
            }
        }
    }

    mod guarded_funcs {
        use super::*;

        #[tokio::test(flavor = "multi_thread")]
        async fn activate_environment_returns_default_when_func_missing() {
            let (_sandbox, ws) = create_workspace();
            let registry = ws.mock_toolchain_registry();
            let toolchain = registry.load("tc-tier1").await.unwrap();

            let output = toolchain
                .activate_environment(UnresolvedVersionSpec::parse("1.2.3").ok())
                .await
                .unwrap();

            assert!(output.env.is_empty());
            assert!(output.paths.is_empty());
        }

        #[tokio::test(flavor = "multi_thread")]
        async fn define_toolchain_config_returns_none_when_func_missing() {
            let (_sandbox, ws) = create_workspace();
            let registry = ws.mock_toolchain_registry();
            let toolchain = registry.load("tc-tier1").await.unwrap();

            assert!(toolchain.define_toolchain_config().await.unwrap().is_none());
        }

        #[tokio::test(flavor = "multi_thread")]
        async fn define_requirements_returns_default_when_func_missing() {
            let (_sandbox, ws) = create_workspace();
            let registry = ws.mock_toolchain_registry();
            let toolchain = registry.load("tc-tier1").await.unwrap();

            let output = registry
                .define_requirements_for(&toolchain, |_| DefineRequirementsInput {
                    context: registry.create_context(),
                    ..Default::default()
                })
                .await
                .unwrap();

            assert!(output.requires.is_empty());
        }

        #[tokio::test(flavor = "multi_thread")]
        async fn extend_task_command_returns_default_when_func_missing() {
            let (_sandbox, ws) = create_workspace();
            let registry = ws.mock_toolchain_registry();
            let toolchain = registry.load("tc-tier1").await.unwrap();

            let output = toolchain
                .extend_task_command(ExtendTaskCommandInput {
                    context: registry.create_context(),
                    ..Default::default()
                })
                .await
                .unwrap();

            assert!(output.command.is_none());
            assert!(output.paths.is_empty());
        }

        #[tokio::test(flavor = "multi_thread")]
        async fn locate_dependencies_root_returns_none_when_func_missing() {
            let (_sandbox, ws) = create_workspace();
            let registry = ws.mock_toolchain_registry();
            let toolchain = registry.load("tc-tier1").await.unwrap();
            let context = registry.create_context();

            let output = toolchain
                .locate_dependencies_root(LocateDependenciesRootInput {
                    starting_dir: context.working_dir.clone(),
                    context,
                    ..Default::default()
                })
                .await
                .unwrap();

            assert!(output.is_none());
        }
    }

    mod define_requirements {
        use super::*;
        use starbase_utils::json::json;

        #[tokio::test(flavor = "multi_thread")]
        async fn returns_requirements_for_setup_toolchain() {
            let (_sandbox, ws) = create_workspace();
            let registry = ws.mock_toolchain_registry();
            let toolchain = registry.load("tc-tier2-reqs").await.unwrap();

            let output = registry
                .define_requirements_for(&toolchain, |_| DefineRequirementsInput {
                    context: registry.create_context(),
                    ..Default::default()
                })
                .await
                .unwrap();

            assert_eq!(
                output.requires,
                vec![ToolchainRequirement {
                    id: Id::raw("tc-tier3"),
                    setup_toolchain: Some(RequirementPhase::Before),
                    setup_environment: None,
                    install_dependencies: None,
                }]
            );
        }

        #[tokio::test(flavor = "multi_thread")]
        async fn requires_for_setup_environment_when_opted_in() {
            let (_sandbox, ws) = create_workspace();
            let registry = ws.mock_toolchain_registry();
            let toolchain = registry.load("tc-tier2-reqs").await.unwrap();

            let output = registry
                .define_requirements_for(&toolchain, |_| DefineRequirementsInput {
                    context: registry.create_context(),
                    toolchain_config: json!({
                        "testRequiresForEnvironment": true,
                    }),
                })
                .await
                .unwrap();

            assert_eq!(
                output.requires,
                vec![ToolchainRequirement {
                    id: Id::raw("tc-tier3"),
                    setup_toolchain: Some(RequirementPhase::Before),
                    setup_environment: Some(RequirementPhase::Before),
                    install_dependencies: None,
                }]
            );
        }

        #[tokio::test(flavor = "multi_thread")]
        async fn returns_requirements_for_setup_environment_from_config() {
            let (_sandbox, ws) = create_workspace();
            let registry = ws.mock_toolchain_registry();
            let toolchain = registry.load("tc-tier2-setup-env").await.unwrap();

            let output = registry
                .define_requirements_for(&toolchain, |_| DefineRequirementsInput {
                    context: registry.create_context(),
                    toolchain_config: json!({
                        "testEnvRequirements": ["tc-tier3"],
                    }),
                })
                .await
                .unwrap();

            assert_eq!(
                output.requires,
                vec![ToolchainRequirement {
                    id: Id::raw("tc-tier3"),
                    setup_toolchain: None,
                    setup_environment: Some(RequirementPhase::Before),
                    install_dependencies: None,
                }]
            );
        }

        // Identifiers are validated when parsing the plugin's output, which
        // names the toolchain that requires the invalid one
        #[tokio::test(flavor = "multi_thread")]
        async fn errors_for_invalid_requirement_ids() {
            let (_sandbox, ws) = create_workspace();
            let registry = ws.mock_toolchain_registry();
            let toolchain = registry.load("tc-tier2-setup-env").await.unwrap();

            let error = registry
                .define_requirements_for(&toolchain, |_| DefineRequirementsInput {
                    context: registry.create_context(),
                    toolchain_config: json!({
                        "testEnvRequirements": ["bad id!"],
                    }),
                })
                .await
                .unwrap_err()
                .to_string();

            assert!(
                error.contains("tc-tier2-setup-env plugin function define_requirements"),
                "{error}"
            );
        }

        #[tokio::test(flavor = "multi_thread")]
        async fn returns_requirements_with_default_phases() {
            let (_sandbox, ws) = create_workspace();
            let registry = ws.mock_toolchain_registry();
            let toolchain = registry.load("tc-tier2-setup-env").await.unwrap();

            let output = registry
                .define_requirements_for(&toolchain, |_| DefineRequirementsInput {
                    context: registry.create_context(),
                    toolchain_config: json!({
                        "testRequires": [
                            { "id": "tc-tier3" },
                            {
                                "id": "tc-tier1",
                                "setup_toolchain": "after",
                                "setup_environment": null,
                                "install_dependencies": "before"
                            },
                        ],
                    }),
                })
                .await
                .unwrap();

            assert_eq!(
                output.requires,
                vec![
                    ToolchainRequirement::new("tc-tier3").unwrap(),
                    ToolchainRequirement {
                        id: Id::raw("tc-tier1"),
                        setup_toolchain: Some(RequirementPhase::After),
                        setup_environment: None,
                        install_dependencies: Some(RequirementPhase::Before),
                    }
                ]
            );
        }
    }

    mod load_with_requirements {
        use super::*;
        use moon_toolchain_plugin::ToolchainRegistry;

        async fn load(registry: &ToolchainRegistry, ids: &[&str]) -> Vec<String> {
            registry
                .load_with_requirements(ids.iter().map(Id::raw).collect(), |toolchain| {
                    DefineRequirementsInput {
                        context: registry.create_context(),
                        toolchain_config: registry.create_config(&toolchain.id),
                    }
                })
                .await
                .unwrap()
                .into_iter()
                .map(|toolchain| toolchain.id.to_string())
                .collect()
        }

        #[tokio::test(flavor = "multi_thread")]
        async fn loads_without_requirements() {
            let (_sandbox, ws) = create_workspace();
            let registry = ws.mock_toolchain_registry();

            assert_eq!(load(&registry, &["tc-tier3"]).await, ["tc-tier3"]);
        }

        #[tokio::test(flavor = "multi_thread")]
        async fn loads_requirements_after_the_provided_toolchains() {
            let (_sandbox, ws) = create_workspace();
            let registry = ws.mock_toolchain_registry();

            assert_eq!(
                load(&registry, &["tc-tier2-reqs", "tc-tier1"]).await,
                ["tc-tier2-reqs", "tc-tier1", "tc-tier3"]
            );
        }

        // Both require `tc-tier3`
        #[tokio::test(flavor = "multi_thread")]
        async fn loads_a_shared_requirement_once() {
            let (_sandbox, ws) = create_workspace();
            let registry = ws.mock_toolchain_registry();

            assert_eq!(
                load(&registry, &["tc-tier2-reqs", "tc-tier3-reqs"]).await,
                ["tc-tier2-reqs", "tc-tier3-reqs", "tc-tier3"]
            );
        }

        #[tokio::test(flavor = "multi_thread")]
        async fn skips_requirements_that_arent_configured() {
            let sandbox = create_empty_sandbox();
            let ws = WorkspaceMocker::new(sandbox.path())
                .with_test_toolchains()
                .update_toolchains_config(|config| {
                    config.plugins.remove(&Id::raw("tc-tier3"));
                });
            let registry = ws.mock_toolchain_registry();

            assert_eq!(load(&registry, &["tc-tier2-reqs"]).await, ["tc-tier2-reqs"]);
        }

        // `tc-tier2-reqs` requires `tc-tier3`, like npm requires Node.js
        #[tokio::test(flavor = "multi_thread")]
        async fn moves_a_provided_toolchain_before_its_requirement() {
            let (_sandbox, ws) = create_workspace();
            let registry = ws.mock_toolchain_registry();

            assert_eq!(
                load(&registry, &["tc-tier1", "tc-tier3", "tc-tier2-reqs"]).await,
                ["tc-tier1", "tc-tier2-reqs", "tc-tier3"]
            );
        }

        // Both require `tc-tier3`
        #[tokio::test(flavor = "multi_thread")]
        async fn moves_each_toolchain_before_a_shared_requirement_in_order() {
            let (_sandbox, ws) = create_workspace();
            let registry = ws.mock_toolchain_registry();

            assert_eq!(
                load(&registry, &["tc-tier3", "tc-tier3-reqs", "tc-tier2-reqs"]).await,
                ["tc-tier3-reqs", "tc-tier2-reqs", "tc-tier3"]
            );
        }

        // `tc-tier3-tool` requires `tc-tier2-reqs`, which is loaded as its
        // requirement, and requires `tc-tier3`
        #[tokio::test(flavor = "multi_thread")]
        async fn moves_a_toolchain_before_the_requirements_of_its_requirements() {
            let sandbox = create_empty_sandbox();
            let ws = WorkspaceMocker::new(sandbox.path())
                .with_test_toolchains()
                .update_toolchains_config(|config| {
                    config
                        .plugins
                        .entry(Id::raw("tc-tier3-tool"))
                        .or_default()
                        .config
                        .insert(
                            "testRequires".into(),
                            serde_json::json!([{ "id": "tc-tier2-reqs" }]),
                        );
                });
            let registry = ws.mock_toolchain_registry();

            assert_eq!(
                load(&registry, &["tc-tier3", "tc-tier3-tool"]).await,
                ["tc-tier3-tool", "tc-tier2-reqs", "tc-tier3"]
            );
        }

        #[tokio::test(flavor = "multi_thread")]
        async fn loads_each_toolchain_once_when_they_require_each_other() {
            let sandbox = create_empty_sandbox();
            let ws = WorkspaceMocker::new(sandbox.path())
                .with_test_toolchains()
                .update_toolchains_config(|config| {
                    config
                        .plugins
                        .entry(Id::raw("tc-tier3-tool"))
                        .or_default()
                        .config
                        .insert(
                            "testRequires".into(),
                            serde_json::json!([{ "id": "tc-tier2-setup-env" }]),
                        );
                    config
                        .plugins
                        .entry(Id::raw("tc-tier2-setup-env"))
                        .or_default()
                        .config
                        .insert(
                            "testRequires".into(),
                            serde_json::json!([{ "id": "tc-tier3-tool" }]),
                        );
                });
            let registry = ws.mock_toolchain_registry();

            assert_eq!(
                load(&registry, &["tc-tier3-tool"]).await,
                ["tc-tier2-setup-env", "tc-tier3-tool"]
            );
        }
    }

    mod locate_dependencies_root {
        use super::*;

        #[tokio::test(flavor = "multi_thread")]
        async fn maps_output_into_a_dependencies_workspace() {
            let (_sandbox, ws) = create_deps_workspace();
            let registry = ws.mock_toolchain_registry();
            let toolchain = registry.load("tc-tier2").await.unwrap();
            let context = registry.create_context();

            let workspace = toolchain
                .locate_dependencies_root(LocateDependenciesRootInput {
                    starting_dir: context.working_dir.clone(),
                    context,
                    ..Default::default()
                })
                .await
                .unwrap()
                .unwrap();

            // The virtual `/workspace` root is converted back to a real path
            assert_eq!(workspace.root, ws.workspace_root);
            assert_eq!(workspace.members, Some(vec!["in".to_string()]));
        }

        #[tokio::test(flavor = "multi_thread")]
        async fn unsets_members_when_no_workspace_detected() {
            let (_sandbox, ws) = create_workspace();
            let registry = ws.mock_toolchain_registry();
            let toolchain = registry.load("tc-tier2").await.unwrap();
            let context = registry.create_context();

            let workspace = toolchain
                .locate_dependencies_root(LocateDependenciesRootInput {
                    starting_dir: context.working_dir.clone(),
                    context,
                    ..Default::default()
                })
                .await
                .unwrap()
                .unwrap();

            // Outside a dependencies workspace, `tc-tier2` returns the
            // working directory as the root, and no members
            assert_eq!(workspace.root, ws.working_dir);
            assert_eq!(workspace.members, None);
        }

        #[tokio::test(flavor = "multi_thread")]
        async fn many_filters_out_toolchains_without_a_root() {
            let (_sandbox, ws) = create_deps_workspace();
            let registry = ws.mock_toolchain_registry();

            let results = registry
                .locate_dependencies_root_many(
                    vec![&Id::raw("tc-tier1"), &Id::raw("tc-tier2")],
                    |_toolchain| LocateDependenciesRootInput {
                        starting_dir: registry.create_context().working_dir,
                        context: registry.create_context(),
                        ..Default::default()
                    },
                )
                .await
                .unwrap();

            // tier1 doesn't support the func, so only tier2 remains
            assert_eq!(results.len(), 1);
            assert_eq!(results[0].id, Id::raw("tc-tier2"));
            assert_eq!(results[0].output.members, Some(vec!["in".to_string()]));
        }
    }

    mod locate_dependencies_roots {
        use super::*;
        use moon_plugin::PluginError;
        use moon_toolchain_plugin::ToolchainRegistry;

        // `tc.lock` roots, where `ws` is a workspace with `packages/*` members
        fn create_roots_workspace(plugin_name: &str) -> (Sandbox, WorkspaceMocker) {
            let sandbox = create_empty_sandbox();

            sandbox.create_file("tc.lock", "");
            sandbox.create_file("tc.root.cfg", "packages/*");
            sandbox.create_file("packages/a/moon.yml", "");
            sandbox.create_file("app/tc.lock", "");
            sandbox.create_file("app/src/moon.yml", "");

            let mocker = WorkspaceMocker::new(sandbox.path())
                .with_test_toolchains()
                .with_test_toolchain_from("tc-tier2", plugin_name);

            (sandbox, mocker)
        }

        async fn locate(
            registry: &ToolchainRegistry,
            id: &str,
            dirs: &[&std::path::Path],
            toolchain_config: serde_json::Value,
        ) -> miette::Result<Vec<Option<DependenciesWorkspace>>> {
            let toolchain = registry.load(id).await.unwrap();

            toolchain
                .locate_dependencies_roots(LocateDependenciesRootsInput {
                    context: registry.create_context(),
                    starting_dirs: dirs
                        .iter()
                        .map(|dir| toolchain.to_virtual_path(dir))
                        .collect(),
                    toolchain_config,
                })
                .await
        }

        async fn create_root(
            registry: &ToolchainRegistry,
            id: &str,
            root: PathBuf,
            members: Option<Vec<String>>,
        ) -> Option<DependenciesWorkspace> {
            let toolchain = registry.load(id).await.unwrap();

            Some(DependenciesWorkspace {
                id: toolchain.id.clone(),
                metadata: toolchain.metadata.clone(),
                members,
                project_role: None,
                root,
            })
        }

        async fn get_expected(
            registry: &ToolchainRegistry,
            sandbox: &Sandbox,
        ) -> Vec<Option<DependenciesWorkspace>> {
            let app = create_root(registry, "tc-tier2", sandbox.path().join("app"), None).await;
            let workspace = create_root(
                registry,
                "tc-tier2",
                sandbox.path().to_path_buf(),
                Some(vec!["packages/*".into()]),
            )
            .await;

            vec![app.clone(), workspace, app]
        }

        #[tokio::test(flavor = "multi_thread")]
        async fn locates_each_dir_in_order_in_a_single_call() {
            let (sandbox, ws) = create_roots_workspace("tc-tier2-batch");
            let registry = ws.mock_toolchain_registry();
            let dirs = [
                sandbox.path().join("app/src"),
                sandbox.path().join("packages/a"),
                sandbox.path().join("app"),
            ];

            let roots = locate(
                &registry,
                "tc-tier2",
                &dirs.iter().map(|dir| dir.as_path()).collect::<Vec<_>>(),
                serde_json::json!({ "testLocateRoots": true }),
            )
            .await
            .unwrap();

            assert_eq!(roots, get_expected(&registry, &sandbox).await);
        }

        // Without `locate_dependencies_roots`, every dir is located with a
        // call of its own, with the same result
        #[tokio::test(flavor = "multi_thread")]
        async fn locates_each_dir_in_order_without_batch_support() {
            let (sandbox, ws) = create_roots_workspace("tc-tier2");
            let registry = ws.mock_toolchain_registry();
            let dirs = [
                sandbox.path().join("app/src"),
                sandbox.path().join("packages/a"),
                sandbox.path().join("app"),
            ];

            let roots = locate(
                &registry,
                "tc-tier2",
                &dirs.iter().map(|dir| dir.as_path()).collect::<Vec<_>>(),
                serde_json::json!({ "testLocateRoots": true }),
            )
            .await
            .unwrap();

            assert_eq!(roots, get_expected(&registry, &sandbox).await);
        }

        #[tokio::test(flavor = "multi_thread")]
        async fn returns_none_for_dirs_without_a_root() {
            let (sandbox, ws) = create_roots_workspace("tc-tier2-batch");
            let registry = ws.mock_toolchain_registry();

            // A lockfile can't be found outside of the workspace
            sandbox.create_file("other/moon.yml", "");
            std::fs::remove_file(sandbox.path().join("tc.lock")).unwrap();

            let roots = locate(
                &registry,
                "tc-tier2",
                &[&sandbox.path().join("other"), &sandbox.path().join("app")],
                serde_json::json!({ "testLocateRoots": true }),
            )
            .await
            .unwrap();

            assert_eq!(
                roots,
                [
                    None,
                    create_root(&registry, "tc-tier2", sandbox.path().join("app"), None).await
                ]
            );
        }

        #[tokio::test(flavor = "multi_thread")]
        async fn returns_none_without_tier_2() {
            let (sandbox, ws) = create_roots_workspace("tc-tier2");
            let registry = ws.mock_toolchain_registry();

            let roots = locate(
                &registry,
                "tc-tier1",
                &[sandbox.path(), &sandbox.path().join("app")],
                serde_json::Value::Null,
            )
            .await
            .unwrap();

            assert_eq!(roots, [None, None]);
        }

        #[tokio::test(flavor = "multi_thread")]
        async fn errors_if_a_root_is_missing_from_the_output() {
            let (sandbox, ws) = create_roots_workspace("tc-tier2-batch");
            let registry = ws.mock_toolchain_registry();

            let error = locate(
                &registry,
                "tc-tier2",
                &[sandbox.path(), &sandbox.path().join("app")],
                serde_json::json!({ "testLocateRoots": true, "testMismatchRoots": true }),
            )
            .await
            .unwrap_err();

            assert!(
                matches!(
                    error.downcast_ref::<PluginError>(),
                    Some(PluginError::MismatchedOutputs {
                        expected: 2,
                        actual: 1,
                        ..
                    })
                ),
                "{error:?}"
            );
        }
    }

    mod in_dependencies_workspace {
        use super::*;

        #[tokio::test(flavor = "multi_thread")]
        async fn matches_the_root_and_member_globs() {
            let (_sandbox, ws) = create_workspace();
            let registry = ws.mock_toolchain_registry();
            let toolchain = registry.load("tc-tier1").await.unwrap();

            let workspace = DependenciesWorkspace {
                root: ws.workspace_root.clone(),
                members: Some(vec!["packages/*".into()]),
                ..Default::default()
            };

            // Root is always within the workspace
            assert_eq!(
                toolchain
                    .in_dependencies_workspace(&workspace, &ws.workspace_root)
                    .unwrap(),
                Some(DependenciesWorkspaceRole::WorkspaceRoot)
            );

            // Matches a member glob
            assert_eq!(
                toolchain
                    .in_dependencies_workspace(&workspace, &ws.workspace_root.join("packages/foo"))
                    .unwrap(),
                Some(DependenciesWorkspaceRole::WorkspaceMember)
            );

            // Doesn't match a member glob
            assert_eq!(
                toolchain
                    .in_dependencies_workspace(&workspace, &ws.workspace_root.join("apps/foo"))
                    .unwrap(),
                None
            );
        }

        // The compiled member globs are cached by their list of members, so
        // workspaces with different members must still match their own
        #[tokio::test(flavor = "multi_thread")]
        async fn matches_each_workspaces_own_members() {
            let (_sandbox, ws) = create_workspace();
            let registry = ws.mock_toolchain_registry();
            let toolchain = registry.load("tc-tier1").await.unwrap();

            let packages = DependenciesWorkspace {
                root: ws.workspace_root.clone(),
                members: Some(vec!["packages/*".into()]),
                ..Default::default()
            };
            let apps = DependenciesWorkspace {
                root: ws.workspace_root.clone(),
                members: Some(vec!["apps/*".into()]),
                ..Default::default()
            };

            for _ in 0..2 {
                assert_eq!(
                    toolchain
                        .in_dependencies_workspace(
                            &packages,
                            &ws.workspace_root.join("packages/foo")
                        )
                        .unwrap(),
                    Some(DependenciesWorkspaceRole::WorkspaceMember)
                );
                assert_eq!(
                    toolchain
                        .in_dependencies_workspace(&packages, &ws.workspace_root.join("apps/foo"))
                        .unwrap(),
                    None
                );
                assert_eq!(
                    toolchain
                        .in_dependencies_workspace(&apps, &ws.workspace_root.join("apps/foo"))
                        .unwrap(),
                    Some(DependenciesWorkspaceRole::WorkspaceMember)
                );
                assert_eq!(
                    toolchain
                        .in_dependencies_workspace(&apps, &ws.workspace_root.join("packages/foo"))
                        .unwrap(),
                    None
                );
            }
        }

        #[tokio::test(flavor = "multi_thread")]
        async fn matches_a_literal_member_with_glob_syntax() {
            let (_sandbox, ws) = create_workspace();
            let registry = ws.mock_toolchain_registry();
            let toolchain = registry.load("tc-tier1").await.unwrap();

            let workspace = DependenciesWorkspace {
                root: ws.workspace_root.clone(),
                members: Some(
                    normalize_member_globs(&toolchain.id, vec!["apps/my app (1)".into()]).unwrap(),
                ),
                ..Default::default()
            };

            assert_eq!(
                toolchain
                    .in_dependencies_workspace(
                        &workspace,
                        &ws.workspace_root.join("apps/my app (1)")
                    )
                    .unwrap(),
                Some(DependenciesWorkspaceRole::WorkspaceMember)
            );
        }

        #[tokio::test(flavor = "multi_thread")]
        async fn empty_members_only_matches_the_root() {
            let (_sandbox, ws) = create_workspace();
            let registry = ws.mock_toolchain_registry();
            let toolchain = registry.load("tc-tier1").await.unwrap();

            let workspace = DependenciesWorkspace {
                root: ws.workspace_root.clone(),
                members: Some(vec![]),
                ..Default::default()
            };

            assert_eq!(
                toolchain
                    .in_dependencies_workspace(&workspace, &ws.workspace_root)
                    .unwrap(),
                Some(DependenciesWorkspaceRole::WorkspaceRoot)
            );

            // A workspace with no members has nothing to match against
            assert_eq!(
                toolchain
                    .in_dependencies_workspace(&workspace, &ws.workspace_root.join("packages/foo"))
                    .unwrap(),
                None
            );
        }

        #[tokio::test(flavor = "multi_thread")]
        async fn no_members_means_a_single_root_package() {
            let (_sandbox, ws) = create_workspace();
            let registry = ws.mock_toolchain_registry();
            let toolchain = registry.load("tc-tier1").await.unwrap();

            let workspace = DependenciesWorkspace {
                root: ws.workspace_root.clone(),
                members: None,
                ..Default::default()
            };

            // The root is the package
            assert_eq!(
                toolchain
                    .in_dependencies_workspace(&workspace, &ws.workspace_root)
                    .unwrap(),
                Some(DependenciesWorkspaceRole::PackageRoot)
            );

            // And is the only package, so there's nothing else to match
            assert_eq!(
                toolchain
                    .in_dependencies_workspace(&workspace, &ws.workspace_root.join("apps/foo"))
                    .unwrap(),
                None
            );
        }
    }

    mod system {
        use super::*;

        #[tokio::test(flavor = "multi_thread")]
        async fn is_built_in_without_a_wasm_plugin() {
            let (_sandbox, ws) = create_workspace();
            let registry = ws.mock_toolchain_registry();

            assert!(
                ws.toolchains_config
                    .plugins
                    .get(&Id::raw("system"))
                    .unwrap()
                    .plugin
                    .is_none()
            );
            assert!(registry.is_registered(&Id::raw("system")).await);

            let toolchain = registry.load("system").await.unwrap();

            assert_eq!(toolchain.id, "system");
            assert_eq!(toolchain.metadata.name, "System");
            assert!(toolchain.locator.is_none());
            assert!(!toolchain.has_func("register_toolchain").await);
            assert!(!toolchain.supports_tier_2().await);
            assert!(!toolchain.supports_tier_3().await);
        }

        #[tokio::test(flavor = "multi_thread")]
        async fn loads_in_order_alongside_wasm_plugins() {
            let (_sandbox, ws) = create_workspace();
            let registry = ws.mock_toolchain_registry();

            // The WASM plugins aren't loaded yet, so they're loaded
            // in parallel, while system is already registered
            let ids = registry
                .load_many(["tc-tier1", "system", "tc-tier2"])
                .await
                .unwrap()
                .into_iter()
                .map(|toolchain| toolchain.id.to_string())
                .collect::<Vec<_>>();

            assert_eq!(ids, ["tc-tier1", "system", "tc-tier2"]);

            // And again once they're all registered
            let ids = registry
                .load_many(["system", "tc-tier2"])
                .await
                .unwrap()
                .into_iter()
                .map(|toolchain| toolchain.id.to_string())
                .collect::<Vec<_>>();

            assert_eq!(ids, ["system", "tc-tier2"]);
        }

        #[tokio::test(flavor = "multi_thread")]
        async fn loads_with_all() {
            let (_sandbox, ws) = create_workspace();
            let registry = ws.mock_toolchain_registry();

            assert!(
                registry
                    .load_all()
                    .await
                    .unwrap()
                    .iter()
                    .any(|toolchain| toolchain.id == "system")
            );
        }

        #[tokio::test(flavor = "multi_thread")]
        async fn skips_func_calls() {
            let (_sandbox, ws) = create_workspace();
            let registry = ws.mock_toolchain_registry();
            let id = Id::raw("system");

            let output = registry
                .extend_task_command_many(vec![&id], |_| ExtendTaskCommandInput {
                    context: registry.create_context(),
                    ..Default::default()
                })
                .await
                .unwrap();

            assert!(output.is_empty());

            let toolchain = registry.load("system").await.unwrap();

            let output = toolchain
                .hash_task_contents(HashTaskContentsInput {
                    context: registry.create_context(),
                    ..Default::default()
                })
                .await
                .unwrap();

            assert!(output.contents.is_empty());
        }

        #[tokio::test(flavor = "multi_thread")]
        async fn errors_for_unguarded_func_calls() {
            let (_sandbox, ws) = create_workspace();
            let registry = ws.mock_toolchain_registry();
            let toolchain = registry.load("system").await.unwrap();

            let error = toolchain
                .initialize_toolchain(InitializeToolchainInput {
                    context: registry.create_context(),
                    ..Default::default()
                })
                .await
                .unwrap_err();

            assert!(error.to_string().contains("does not implement"));
        }

        #[tokio::test(flavor = "multi_thread")]
        async fn converts_paths_like_wasm_plugins() {
            let (_sandbox, ws) = create_workspace();
            let registry = ws.mock_toolchain_registry();
            let system = registry.load("system").await.unwrap();
            let wasm = registry.load("tc-tier1").await.unwrap();
            let path = ws.workspace_root.join("apps/foo");

            assert_eq!(system.to_virtual_path(&path), wasm.to_virtual_path(&path));
            assert_ne!(
                system.to_virtual_path(&path).to_string(),
                path.to_string_lossy()
            );
            assert_eq!(
                system
                    .to_real_path(system.to_virtual_path(&path))
                    .to_path_buf(),
                path
            );
        }
    }
}
