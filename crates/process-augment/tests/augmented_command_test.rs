use moon_app_context::AppContext;
use moon_common::Id;
use moon_env_var::GlobalEnvBag;
use moon_pdk_api::SetupToolchainInput;
use moon_process::Command;
use moon_process_augment::AugmentedCommand;
use moon_test_utils::WorkspaceMocker;
use moon_toolchain_plugin::ToolchainPlugin;
use proto_core::UnresolvedVersionSpec;
use proto_core::warpgate::find_debug_locator;
use starbase_sandbox::{Sandbox, create_empty_sandbox};
use std::ffi::OsString;
use std::fs;
use std::path::Path;
use std::sync::Arc;

// The `tc-tier3-tool` test toolchain registers a real proto tool, and is
// configured with a version, but is never installed within the sandbox
fn create_workspace() -> (Sandbox, WorkspaceMocker) {
    let sandbox = create_empty_sandbox();
    let mocker = WorkspaceMocker::new(sandbox.path())
        .with_test_toolchains()
        .update_toolchains_config(|config| {
            config.plugins.entry(Id::raw("tc-tier3-tool")).or_default();
        });

    (sandbox, mocker)
}

// Pretend the tool was previously installed by proto, so that setting up the
// toolchain resolves and locates it instead of attempting a real install
fn install_toolchain_tool(sandbox: &Sandbox, with_exe: bool) {
    install_tool(sandbox, "tc-tier3-tool", with_exe);
}

fn install_tool(sandbox: &Sandbox, id: &str, with_exe: bool) {
    let dir = sandbox.path().join(".proto/tools").join(id);

    fs::create_dir_all(dir.join("1.2.3/bin")).unwrap();
    fs::write(
        dir.join("manifest.json"),
        r#"{ "installed_versions": ["1.2.3"] }"#,
    )
    .unwrap();

    if with_exe {
        fs::write(dir.join("1.2.3/bin/tc-tool"), "").unwrap();
    }
}

async fn setup_toolchain(app_context: &AppContext) -> Arc<ToolchainPlugin> {
    let toolchain = app_context
        .toolchain_registry
        .load("tc-tier3-tool")
        .await
        .unwrap();

    toolchain
        .setup_toolchain(
            SetupToolchainInput {
                configured_version: UnresolvedVersionSpec::parse("1.2.3").ok(),
                context: app_context.toolchain_registry.create_context(),
                ..Default::default()
            },
            None,
            || Ok(()),
        )
        .await
        .unwrap();

    toolchain
}

fn get_env<'a>(command: &'a Command, key: &str) -> Option<&'a str> {
    command
        .env
        .get(&OsString::from(key))
        .map(|value| value.get_value().unwrap().to_str().unwrap())
}

mod augmented_command {
    use super::*;

    mod inherit_from_toolchains {
        use super::*;

        // Setting up a toolchain is what puts its executables on disk, so a
        // toolchain that was merely declared in the workspace cannot be located.
        // https://github.com/moonrepo/moon/issues/2691
        #[tokio::test(flavor = "multi_thread")]
        async fn doesnt_locate_toolchains_that_have_not_been_setup() {
            let (_sandbox, mocker) = create_workspace();
            let app_context = mocker.mock_app_context();
            let bag = GlobalEnvBag::default();

            let mut command = AugmentedCommand::create(&app_context, &bag, "noop");

            // Would fail with `proto::locate::missing_executable` if we
            // attempted to locate the uninstalled toolchain
            command.inherit_from_toolchains(None, None).await.unwrap();

            let command = command.augment();

            assert!(command.paths.is_empty());
        }

        // The version is what `proto` uses to resolve the tool at runtime, and
        // is safe to inherit even when the tool hasn't been installed yet
        #[tokio::test(flavor = "multi_thread")]
        async fn inherits_versions_of_toolchains_that_have_not_been_setup() {
            let (_sandbox, mocker) = create_workspace();
            let app_context = mocker.mock_app_context();
            let bag = GlobalEnvBag::default();

            let mut command = AugmentedCommand::create(&app_context, &bag, "noop");
            command.inherit_from_toolchains(None, None).await.unwrap();

            let command = command.augment();

            assert_eq!(
                get_env(&command, "PROTO_TC_TIER3_TOOL_VERSION"),
                Some("1.2.3")
            );
        }

        #[tokio::test(flavor = "multi_thread")]
        async fn locates_toolchains_that_have_been_setup() {
            let (sandbox, mocker) = create_workspace();

            install_toolchain_tool(&sandbox, true);

            let app_context = mocker.mock_app_context();
            let bag = GlobalEnvBag::default();
            let toolchain = setup_toolchain(&app_context).await;

            assert!(toolchain.is_setup());

            let mut command = AugmentedCommand::create(&app_context, &bag, "noop");
            command.inherit_from_toolchains(None, None).await.unwrap();

            let command = command.augment();

            let bin_dir = sandbox.path().join(".proto/tools/tc-tier3-tool/1.2.3/bin");

            // Compare as paths, as `OsString` equality is byte-wise, and Windows
            // would receive `\` separators from proto but `/` from the join above
            assert!(command.paths.iter().any(|path| Path::new(path) == bin_dir));
        }

        #[tokio::test(flavor = "multi_thread")]
        async fn restores_cached_toolchain_links_without_reinstalling() {
            let (sandbox, mocker) = create_workspace();
            install_toolchain_tool(&sandbox, true);

            let executable = format!("tc-tool{}", std::env::consts::EXE_SUFFIX);
            let bin = mocker.proto_env.store.bin_dir.join(&executable);
            let shim = mocker.proto_env.store.shims_dir.join(&executable);
            assert!(!bin.exists());
            assert!(!shim.exists());

            let app_context = mocker.mock_app_context();
            let registry = &app_context.toolchain_registry;
            let toolchain = registry.load("tc-tier3-tool").await.unwrap();

            for _ in 0..2 {
                toolchain
                    .setup_toolchain(
                        SetupToolchainInput {
                            configured_version: UnresolvedVersionSpec::parse("1.2.3").ok(),
                            context: registry.create_context(),
                            ..Default::default()
                        },
                        None,
                        || panic!("cached toolchain should not be reinstalled"),
                    )
                    .await
                    .unwrap();

                assert!(toolchain.is_setup());
                assert!(bin.exists());
                assert!(shim.exists());
            }
        }

        // Guards the tests above: locating this toolchain must actually be
        // capable of failing, otherwise they would pass for the wrong reason
        // if the plugin ever stopped registering a proto tool
        #[tokio::test(flavor = "multi_thread")]
        async fn locating_a_toolchain_without_executables_fails() {
            let (sandbox, mocker) = create_workspace();

            install_toolchain_tool(&sandbox, false);

            let app_context = mocker.mock_app_context();
            let toolchain = setup_toolchain(&app_context).await;

            assert!(toolchain.is_setup());

            let error = toolchain
                .get_command_paths(UnresolvedVersionSpec::parse("1.2.3").ok())
                .await
                .unwrap_err();

            assert!(error.to_string().contains("Unable to find an executable"));
        }
    }

    // https://github.com/moonrepo/moon/issues/2568
    mod activate_environment {
        use super::*;

        #[tokio::test(flavor = "multi_thread")]
        async fn activates_toolchains_that_have_been_setup() {
            let (sandbox, mocker) = create_workspace();

            install_toolchain_tool(&sandbox, true);

            let app_context = mocker.mock_app_context();
            let bag = GlobalEnvBag::default();

            setup_toolchain(&app_context).await;

            let mut command = AugmentedCommand::create(&app_context, &bag, "noop");
            command.inherit_from_toolchains(None, None).await.unwrap();

            let command = command.augment();
            let tool_dir = sandbox.path().join(".proto/tools/tc-tier3-tool/1.2.3");

            assert_eq!(
                get_env(&command, "TC_TOOL_HOME").map(Path::new),
                Some(tool_dir.as_path())
            );
            assert_eq!(
                get_env(&command, "TC_TOOL_ACTIVATED_VERSION"),
                Some("1.2.3")
            );
        }

        #[tokio::test(flavor = "multi_thread")]
        async fn prepends_activated_paths_before_executable_paths() {
            let (sandbox, mocker) = create_workspace();

            install_toolchain_tool(&sandbox, true);

            let app_context = mocker.mock_app_context();
            let bag = GlobalEnvBag::default();

            setup_toolchain(&app_context).await;

            let mut command = AugmentedCommand::create(&app_context, &bag, "noop");
            command.inherit_from_toolchains(None, None).await.unwrap();

            let command = command.augment();
            let tool_dir = sandbox.path().join(".proto/tools/tc-tier3-tool/1.2.3");

            // The plugin returns a virtual path, which must be converted
            let activated_index = command
                .paths
                .iter()
                .position(|path| Path::new(path) == tool_dir.join("activated"))
                .expect("activated path missing");
            let bin_index = command
                .paths
                .iter()
                .position(|path| Path::new(path) == tool_dir.join("bin"))
                .expect("bin path missing");

            assert!(activated_index < bin_index);
        }

        #[tokio::test(flavor = "multi_thread")]
        async fn appends_globals_paths_after_executable_paths_of_every_toolchain() {
            let sandbox = create_empty_sandbox();
            let mocker = WorkspaceMocker::new(sandbox.path())
                .with_test_toolchains()
                .update_toolchains_config(|config| {
                    config.plugins.entry(Id::raw("tc-tier3-tool")).or_default();

                    // A second toolchain with the same plugin, and so the same globals
                    let other = config.plugins.entry(Id::raw("tc-tier3-other")).or_default();
                    other.plugin = Some(find_debug_locator("tc_tier3_tool").unwrap());
                    other.version = UnresolvedVersionSpec::parse("1.2.3").ok();
                });

            install_tool(&sandbox, "tc-tier3-tool", true);
            install_tool(&sandbox, "tc-tier3-other", true);

            // Like ~/.bun/bin, a globals directory may contain another
            // version of a tool, which must not shadow the configured one
            let globals_dir = sandbox.path().join(".home/.tc-tool/bin");
            fs::create_dir_all(&globals_dir).unwrap();

            let app_context = mocker.mock_app_context();
            let registry = &app_context.toolchain_registry;
            let bag = GlobalEnvBag::default();

            for id in ["tc-tier3-tool", "tc-tier3-other"] {
                registry
                    .load(id)
                    .await
                    .unwrap()
                    .setup_toolchain(
                        SetupToolchainInput {
                            configured_version: UnresolvedVersionSpec::parse("1.2.3").ok(),
                            context: registry.create_context(),
                            ..Default::default()
                        },
                        None,
                        || Ok(()),
                    )
                    .await
                    .unwrap();
            }

            let mut command = AugmentedCommand::create(&app_context, &bag, "noop");
            command.inherit_from_toolchains(None, None).await.unwrap();

            let command = command.augment();
            let index_of = |dir: &Path| {
                command
                    .paths
                    .iter()
                    .position(|path| Path::new(path) == dir)
                    .unwrap_or_else(|| panic!("{} missing from paths", dir.display()))
            };
            let globals_index = index_of(&globals_dir);

            for id in ["tc-tier3-tool", "tc-tier3-other"] {
                let bin_dir = sandbox
                    .path()
                    .join(".proto/tools")
                    .join(id)
                    .join("1.2.3/bin");

                assert!(index_of(&bin_dir) < globals_index);
            }
        }

        #[tokio::test(flavor = "multi_thread")]
        async fn doesnt_override_existing_env_vars() {
            let (sandbox, mocker) = create_workspace();

            install_toolchain_tool(&sandbox, true);

            let app_context = mocker.mock_app_context();
            let bag = GlobalEnvBag::default();

            setup_toolchain(&app_context).await;

            // Like a task's `env` setting
            let mut command = AugmentedCommand::create(&app_context, &bag, "noop");
            command.env("TC_TOOL_HOME", "/custom/home");
            command.inherit_from_toolchains(None, None).await.unwrap();

            let command = command.augment();

            assert_eq!(get_env(&command, "TC_TOOL_HOME"), Some("/custom/home"));
            assert_eq!(
                get_env(&command, "TC_TOOL_ACTIVATED_VERSION"),
                Some("1.2.3")
            );
        }

        #[tokio::test(flavor = "multi_thread")]
        async fn doesnt_activate_toolchains_that_have_not_been_setup() {
            let (_sandbox, mocker) = create_workspace();
            let app_context = mocker.mock_app_context();
            let bag = GlobalEnvBag::default();

            let mut command = AugmentedCommand::create(&app_context, &bag, "noop");
            command.inherit_from_toolchains(None, None).await.unwrap();

            let command = command.augment();

            assert_eq!(get_env(&command, "TC_TOOL_HOME"), None);
            assert_eq!(get_env(&command, "TC_TOOL_ACTIVATED_VERSION"), None);
        }

        #[tokio::test(flavor = "multi_thread")]
        async fn doesnt_activate_toolchains_forced_to_globals() {
            let (sandbox, mocker) = create_workspace();

            install_toolchain_tool(&sandbox, true);

            let app_context = mocker.mock_app_context();
            let bag = GlobalEnvBag::default();
            bag.set("MOON_TOOLCHAIN_FORCE_GLOBALS", "tc-tier3-tool");

            setup_toolchain(&app_context).await;

            let mut command = AugmentedCommand::create(&app_context, &bag, "noop");
            command.inherit_from_toolchains(None, None).await.unwrap();

            let command = command.augment();

            assert_eq!(get_env(&command, "TC_TOOL_HOME"), None);
            assert!(command.paths.is_empty());
        }
    }

    mod apply_paths {
        use super::*;
        use std::env;

        // https://github.com/moonrepo/moon/issues/2818 (rqk8s7)
        #[tokio::test(flavor = "multi_thread")]
        async fn skips_paths_that_cant_be_joined_into_path() {
            let (sandbox, mocker) = create_workspace();
            let app_context = mocker.mock_app_context();
            let bag = GlobalEnvBag::default();

            let valid = sandbox.path().join("packages/a/node_modules/.bin");
            let invalid = if cfg!(windows) {
                sandbox.path().join("packages/a\"b/node_modules/.bin")
            } else {
                sandbox.path().join("packages/a:b/node_modules/.bin")
            };

            let mut command = AugmentedCommand::create(&app_context, &bag, "noop");
            command.apply_paths(vec![invalid, valid]);

            let command = command.augment();

            // Separators are normalized on Windows, so compare components
            assert_eq!(command.paths.len(), 1);
            assert!(Path::new(&command.paths[0]).ends_with("packages/a/node_modules/.bin"));
            assert!(env::join_paths(&command.paths).is_ok());
        }
    }

    // Relies on a `bash` and `sh` shell, and a script as their replacement
    #[cfg(unix)]
    mod shell {
        use super::*;
        use moon_process::ShellType;

        // A dependency's `bash` or `sh` bin in `node_modules/.bin`, which is added
        // to `PATH` by the JavaScript toolchain, must not replace the shell of the task.
        // https://github.com/moonrepo/moon/issues/2818 (uqu850)
        async fn assert_isnt_replaced_by_a_shell_in_added_paths(shell: ShellType) {
            use std::os::unix::fs::PermissionsExt;

            let (sandbox, mocker) = create_workspace();
            let app_context = mocker.mock_app_context();
            let bag = GlobalEnvBag::default();

            let bin_dir = sandbox.path().join("node_modules/.bin");
            sandbox.create_file(
                format!("node_modules/.bin/{shell}"),
                "#!/bin/sh\necho hijacked\n",
            );
            fs::set_permissions(
                bin_dir.join(shell.to_string()),
                fs::Permissions::from_mode(0o755),
            )
            .unwrap();

            let mut command = AugmentedCommand::create(&app_context, &bag, "noop");
            command.set_script("echo real");
            command.set_shell(shell);
            command.apply_paths(vec![bin_dir]);

            let output = command
                .augment()
                .create_sync_command()
                .unwrap()
                .output()
                .unwrap();

            assert_eq!(String::from_utf8_lossy(&output.stdout), "real\n");
        }

        #[tokio::test(flavor = "multi_thread")]
        async fn isnt_replaced_by_a_bash_in_added_paths() {
            assert_isnt_replaced_by_a_shell_in_added_paths(ShellType::Bash).await;
        }

        // The shell of the suite's case
        #[tokio::test(flavor = "multi_thread")]
        async fn isnt_replaced_by_a_sh_in_added_paths() {
            assert_isnt_replaced_by_a_shell_in_added_paths(ShellType::Sh).await;
        }
    }
}
