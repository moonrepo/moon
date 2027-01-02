#![allow(clippy::field_reassign_with_default)]

mod utils;

use moon_action::ActionNode;
use moon_action_context::ActionContext;
use moon_affected::Affected;
use moon_common::is_ci;
use moon_config::*;
use moon_env_var::GlobalEnvBag;
use moon_process::{Command, Env, Executable, StdinMode};
use moon_task::{Target, TargetLocator, TaskOptionAffectedFiles};
use moon_task_hasher::TaskHasher;
use moon_task_runner::command_builder::CommandBuilder;
use std::env;
use std::ffi::OsString;
use utils::*;

fn get_env<'a>(command: &'a Command, key: &str) -> Option<&'a str> {
    command
        .env
        .get(&OsString::from(key))
        .map(|v| v.get_value().unwrap().to_str().unwrap())
}

fn get_args(command: &Command) -> Vec<&str> {
    command
        .args
        .iter()
        .map(|arg| arg.value.to_str().unwrap())
        .collect()
}

mod command_builder {
    use super::*;

    #[tokio::test(flavor = "multi_thread")]
    async fn sets_cwd_to_project_root() {
        let container = TaskRunnerContainer::new("builder", "base").await;
        let command = container.create_command(ActionContext::default()).await;

        assert_eq!(
            command.cwd.as_deref(),
            Some(container.sandbox.path().join("project").as_os_str())
        );
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn sets_cwd_to_workspace_root() {
        let container = TaskRunnerContainer::new("builder", "base").await;
        let command = container
            .create_command_with_config(ActionContext::default(), |task, _| {
                task.options.run_from_workspace_root = true;
            })
            .await;

        assert_eq!(
            command.cwd.as_deref(),
            Some(container.sandbox.path().as_os_str())
        );
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn extensions_can_extend_toolchain_changes() {
        let container = TaskRunnerContainer::new("toolchain-extension", "test-ext-and-tc").await;
        let command = container.create_command(ActionContext::default()).await;

        assert_eq!(get_args(&command), vec!["from-ext", "from-tc"]);
        assert_eq!(get_env(&command, "FROM_TC").unwrap(), "overwritten");
        assert_eq!(get_env(&command, "FROM_EXT").unwrap(), "original");
    }

    mod command {
        use super::*;

        #[tokio::test(flavor = "multi_thread")]
        async fn can_replace_bin_from_extension() {
            let container = TaskRunnerContainer::new("extension", "command").await;
            let command = container.create_command(ActionContext::default()).await;

            assert_eq!(command.exe.as_os_str(), "new-command");
        }

        #[tokio::test(flavor = "multi_thread")]
        async fn can_replace_bin_from_toolchain() {
            let container = TaskRunnerContainer::new("toolchain", "command").await;
            let command = container.create_command(ActionContext::default()).await;

            assert_eq!(command.exe.as_os_str(), "new-command");
        }
    }

    mod script {
        use super::*;

        #[tokio::test(flavor = "multi_thread")]
        async fn can_replace_script_from_extension() {
            let container =
                TaskRunnerContainer::new_for_project("extension", "script", "script").await;
            let command = container.create_command(ActionContext::default()).await;

            assert_eq!(command.exe.as_os_str(), "wrapped=$(bin --flag)");
        }

        #[tokio::test(flavor = "multi_thread")]
        async fn can_replace_script_from_toolchain() {
            let container =
                TaskRunnerContainer::new_for_project("toolchain", "script", "script").await;
            let command = container.create_command(ActionContext::default()).await;

            assert_eq!(command.exe.as_os_str(), "wrapped=$(bin --flag)");
        }
    }

    mod args {
        use super::*;

        #[tokio::test(flavor = "multi_thread")]
        async fn inherits_task_args() {
            let container = TaskRunnerContainer::new("builder", "base").await;
            let command = container.create_command(ActionContext::default()).await;

            assert_eq!(get_args(&command), vec!["arg", "--opt"]);
        }

        #[tokio::test(flavor = "multi_thread")]
        async fn inherits_when_a_task_dep() {
            let container = TaskRunnerContainer::new("builder", "base").await;
            let command = container
                .create_command_with_config(ActionContext::default(), |_, node| {
                    if let ActionNode::RunTask(inner) = node {
                        inner.args.push("extra-arg".into());
                    }
                })
                .await;

            assert_eq!(get_args(&command), vec!["arg", "--opt", "extra-arg"]);
        }

        #[tokio::test(flavor = "multi_thread")]
        async fn inherits_passthrough_args_when_a_primary_target() {
            let container = TaskRunnerContainer::new("builder", "base").await;

            let mut context = ActionContext::default();
            context.passthrough_args.push("--passthrough".into());
            context
                .primary_targets
                .insert(Target::new("project", "base").unwrap());

            let command = container.create_command(context).await;

            assert_eq!(get_args(&command), vec!["arg", "--opt", "--passthrough"]);
        }

        #[tokio::test(flavor = "multi_thread")]
        async fn inherits_passthrough_args_when_an_all_initial_target() {
            let container = TaskRunnerContainer::new("builder", "base").await;

            let mut context = ActionContext::default();
            context.passthrough_args.push("--passthrough".into());
            context
                .initial_targets
                .insert(TargetLocator::Qualified(Target::parse(":base").unwrap()));

            let command = container.create_command(context).await;

            assert_eq!(get_args(&command), vec!["arg", "--opt", "--passthrough"]);
        }

        #[tokio::test(flavor = "multi_thread")]
        async fn doesnt_inherit_passthrough_args_when_not_a_target() {
            let container = TaskRunnerContainer::new("builder", "base").await;

            let mut context = ActionContext::default();
            context.passthrough_args.push("--passthrough".into());
            context
                .primary_targets
                .insert(Target::new("other-project", "base").unwrap());

            let command = container.create_command(context).await;

            assert_eq!(get_args(&command), vec!["arg", "--opt"]);
        }

        #[tokio::test(flavor = "multi_thread")]
        async fn passthrough_comes_after_node_deps() {
            let container = TaskRunnerContainer::new("builder", "base").await;

            let mut context = ActionContext::default();
            context.passthrough_args.push("--passthrough".into());
            context
                .primary_targets
                .insert(Target::new("project", "base").unwrap());

            let command = container
                .create_command_with_config(context, |_, node| {
                    if let ActionNode::RunTask(inner) = node {
                        inner.args.push("extra-arg".into());
                    }
                })
                .await;

            assert_eq!(
                get_args(&command),
                vec!["arg", "--opt", "extra-arg", "--passthrough"]
            );
        }

        mod extension {
            use super::*;

            #[tokio::test(flavor = "multi_thread")]
            async fn can_empty_args() {
                let container = TaskRunnerContainer::new("extension", "args-empty").await;
                let command = container.create_command(ActionContext::default()).await;

                assert!(command.args.is_empty());
            }

            #[tokio::test(flavor = "multi_thread")]
            async fn can_append_args() {
                let container = TaskRunnerContainer::new("extension", "args-append").await;
                let command = container.create_command(ActionContext::default()).await;

                assert_eq!(get_args(&command), vec!["--flag", "new", "arg"]);
            }

            #[tokio::test(flavor = "multi_thread")]
            async fn can_prepend_args() {
                let container = TaskRunnerContainer::new("extension", "args-prepend").await;
                let command = container.create_command(ActionContext::default()).await;

                assert_eq!(get_args(&command), vec!["new", "arg", "--flag"]);
            }

            #[tokio::test(flavor = "multi_thread")]
            async fn can_replace_args() {
                let container = TaskRunnerContainer::new("extension", "args-replace").await;
                let command = container.create_command(ActionContext::default()).await;

                assert_eq!(get_args(&command), vec!["new", "arg"]);
            }
        }

        mod toolchain {
            use super::*;

            #[tokio::test(flavor = "multi_thread")]
            async fn can_empty_args() {
                let container = TaskRunnerContainer::new("toolchain", "args-empty").await;
                let command = container.create_command(ActionContext::default()).await;

                assert!(command.args.is_empty());
            }

            #[tokio::test(flavor = "multi_thread")]
            async fn can_append_args() {
                let container = TaskRunnerContainer::new("toolchain", "args-append").await;
                let command = container.create_command(ActionContext::default()).await;

                assert_eq!(get_args(&command), vec!["--flag", "new", "arg"]);
            }

            #[tokio::test(flavor = "multi_thread")]
            async fn can_prepend_args() {
                let container = TaskRunnerContainer::new("toolchain", "args-prepend").await;
                let command = container.create_command(ActionContext::default()).await;

                assert_eq!(get_args(&command), vec!["new", "arg", "--flag"]);
            }

            #[tokio::test(flavor = "multi_thread")]
            async fn can_replace_args() {
                let container = TaskRunnerContainer::new("toolchain", "args-replace").await;
                let command = container.create_command(ActionContext::default()).await;

                assert_eq!(get_args(&command), vec!["new", "arg"]);
            }
        }
    }

    mod env_vars {
        use super::*;

        #[tokio::test(flavor = "multi_thread")]
        async fn sets_pwd() {
            let container = TaskRunnerContainer::new("builder", "base").await;
            let command = container.create_command(ActionContext::default()).await;

            assert_eq!(
                get_env(&command, "PWD").unwrap(),
                container.sandbox.path().join("project").to_str().unwrap()
            );
        }

        #[tokio::test(flavor = "multi_thread")]
        async fn inherits_task_env() {
            let container = TaskRunnerContainer::new("builder", "base").await;
            let command = container.create_command(ActionContext::default()).await;

            assert_eq!(get_env(&command, "KEY").unwrap(), "value");
        }

        #[tokio::test(flavor = "multi_thread")]
        async fn inherits_when_a_task_dep() {
            let container = TaskRunnerContainer::new("builder", "base").await;
            let command = container
                .create_command_with_config(ActionContext::default(), |_, node| {
                    if let ActionNode::RunTask(inner) = node {
                        inner.env.insert("ANOTHER".into(), Some("value".into()));
                    }
                })
                .await;

            assert_eq!(get_env(&command, "ANOTHER").unwrap(), "value");
        }

        #[tokio::test(flavor = "multi_thread")]
        async fn can_overwrite_env_via_task_dep() {
            let container = TaskRunnerContainer::new("builder", "base").await;
            let command = container
                .create_command_with_config(ActionContext::default(), |_, node| {
                    if let ActionNode::RunTask(inner) = node {
                        inner.env.insert("KEY".into(), Some("overwritten".into()));
                    }
                })
                .await;

            assert_eq!(get_env(&command, "KEY").unwrap(), "overwritten");
        }

        #[tokio::test(flavor = "multi_thread")]
        async fn cannot_overwrite_system_env_via_task_dep() {
            let container = TaskRunnerContainer::new("builder", "base").await;
            let command = container
                .create_command_with_config(ActionContext::default(), |_, node| {
                    if let ActionNode::RunTask(inner) = node {
                        inner.env.insert("KEY".into(), Some("overwritten".into()));
                        inner.env.insert("UNSET_ME".into(), None);
                    }
                })
                .await;

            assert_eq!(
                command.env.get(&OsString::from("KEY")).unwrap(),
                &Env::SetIfMissing(OsString::from("overwritten"))
            );
            assert_eq!(
                command.env.get(&OsString::from("UNSET_ME")).unwrap(),
                &Env::Unset
            );
        }

        #[tokio::test(flavor = "multi_thread")]
        async fn can_overwrite_system_env_via_task_dep_when_overridden() {
            let container =
                TaskRunnerContainer::new_for_project("builder", "dotenv", "override-keys").await;
            let command = container
                .create_command_with_config(ActionContext::default(), |_, node| {
                    if let ActionNode::RunTask(inner) = node {
                        inner.env.insert("KEY1".into(), Some("from-dep".into()));
                        inner.env.insert("KEY2".into(), Some("from-dep".into()));
                    }
                })
                .await;

            // Only the listed variable overrides the system
            assert_eq!(
                command.env.get(&OsString::from("KEY1")).unwrap(),
                &Env::Set(OsString::from("from-dep"))
            );
            assert_eq!(
                command.env.get(&OsString::from("KEY2")).unwrap(),
                &Env::SetIfMissing(OsString::from("from-dep"))
            );
        }

        #[tokio::test(flavor = "multi_thread")]
        async fn cannot_overwrite_built_in_env() {
            let container = TaskRunnerContainer::new("builder", "base").await;
            let command = container
                .create_command_with_config(ActionContext::default(), |_, node| {
                    if let ActionNode::RunTask(inner) = node {
                        inner.env.insert("PWD".into(), Some("overwritten".into()));
                        inner
                            .env
                            .insert("MOON_PROJECT_ID".into(), Some("overwritten".into()));
                        inner
                            .env
                            .insert("PROTO_VERSION".into(), Some("overwritten".into()));
                    }
                })
                .await;

            assert_ne!(get_env(&command, "PWD").unwrap(), "overwritten");
            assert_ne!(get_env(&command, "MOON_PROJECT_ID").unwrap(), "overwritten");
            assert_ne!(get_env(&command, "PROTO_VERSION").unwrap(), "overwritten");
        }

        #[tokio::test(flavor = "multi_thread")]
        async fn cannot_overwrite_system_env_from_task_env() {
            let container =
                TaskRunnerContainer::new_for_project("builder", "dotenv", "project").await;
            let command = container.create_command(ActionContext::default()).await;

            assert_eq!(
                command.env.get(&OsString::from("KEY1")).unwrap(),
                &Env::SetIfMissing(OsString::from("value1"))
            );
        }

        mod env_override {
            use super::*;

            #[tokio::test(flavor = "multi_thread")]
            async fn can_overwrite_system_env_from_task_env() {
                let container =
                    TaskRunnerContainer::new_for_project("builder", "dotenv", "override-all").await;
                let command = container.create_command(ActionContext::default()).await;

                assert_eq!(
                    command.env.get(&OsString::from("KEY1")).unwrap(),
                    &Env::Set(OsString::from("value1"))
                );
                assert_eq!(
                    command.env.get(&OsString::from("UNSET_ME")).unwrap(),
                    &Env::Unset
                );
            }

            // Overriding would remove the paths of toolchains
            #[tokio::test(flavor = "multi_thread")]
            async fn cannot_overwrite_system_path() {
                let container =
                    TaskRunnerContainer::new_for_project("builder", "dotenv", "override-all").await;
                let command = container.create_command(ActionContext::default()).await;

                assert_eq!(
                    command.env.get(&OsString::from("PATH")).unwrap(),
                    &Env::SetIfMissing(OsString::from("/custom/bin"))
                );
            }

            #[tokio::test(flavor = "multi_thread")]
            async fn cannot_overwrite_system_env_from_env_file() {
                let container =
                    TaskRunnerContainer::new_for_project("builder", "dotenv", "override-all").await;
                container.env_bag.set("KEY3", "system");

                let command = container.create_command(ActionContext::default()).await;

                assert!(!command.contains_env("KEY3"));
            }

            #[tokio::test(flavor = "multi_thread")]
            async fn only_overwrites_listed_system_env() {
                let container =
                    TaskRunnerContainer::new_for_project("builder", "dotenv", "override-keys")
                        .await;
                let command = container.create_command(ActionContext::default()).await;

                assert_eq!(
                    command.env.get(&OsString::from("KEY1")).unwrap(),
                    &Env::Set(OsString::from("value1"))
                );
                assert_eq!(
                    command.env.get(&OsString::from("KEY2")).unwrap(),
                    &Env::SetIfMissing(OsString::from("value2"))
                );
            }
        }

        #[tokio::test(flavor = "multi_thread")]
        async fn can_unset_system_env_from_task_env() {
            let container =
                TaskRunnerContainer::new_for_project("builder", "dotenv", "unset-system").await;
            let command = container.create_command(ActionContext::default()).await;

            assert_eq!(
                command
                    .env
                    .get(&OsString::from("UNSET_SYSTEM_LOCAL"))
                    .unwrap(),
                &Env::Unset
            );
        }
        #[tokio::test(flavor = "multi_thread")]
        async fn can_unset_system_env_from_env_file() {
            let container =
                TaskRunnerContainer::new_for_project("builder", "dotenv", "unset-system").await;
            let command = container.create_command(ActionContext::default()).await;

            assert_eq!(
                command
                    .env
                    .get(&OsString::from("UNSET_SYSTEM_FILE"))
                    .unwrap(),
                &Env::Unset
            );
        }

        #[tokio::test(flavor = "multi_thread")]
        async fn null_task_env_still_inherits_from_env_file() {
            let container =
                TaskRunnerContainer::new_for_project("builder", "dotenv", "unset-system").await;
            let command = container.create_command(ActionContext::default()).await;

            // `null` only skips the system var, the env file value still applies
            assert_eq!(
                command
                    .env
                    .get(&OsString::from("INHERIT_FROM_FILE"))
                    .unwrap(),
                &Env::Set(OsString::from("from-file"))
            );
        }

        #[tokio::test(flavor = "multi_thread")]
        async fn null_task_env_inherits_env_file_over_system() {
            let container =
                TaskRunnerContainer::new_for_project("builder", "dotenv", "unset-system").await;
            container.env_bag.set("INHERIT_FROM_FILE", "system");

            let command = container.create_command(ActionContext::default()).await;

            // The env file wins over the ignored system var
            assert_eq!(
                command
                    .env
                    .get(&OsString::from("INHERIT_FROM_FILE"))
                    .unwrap(),
                &Env::Set(OsString::from("from-file"))
            );
        }

        #[tokio::test(flavor = "multi_thread")]
        async fn cannot_overwrite_task_env_from_env_file() {
            let container =
                TaskRunnerContainer::new_for_project("builder", "dotenv", "project").await;
            let command = container.create_command(ActionContext::default()).await;

            assert_eq!(get_env(&command, "KEY2").unwrap(), "value2");
        }

        #[tokio::test(flavor = "multi_thread")]
        async fn cannot_overwrite_system_env_from_env_file() {
            let container =
                TaskRunnerContainer::new_for_project("builder", "dotenv", "project").await;
            container.env_bag.set("KEY3", "system");

            let command = container.create_command(ActionContext::default()).await;

            assert!(!command.contains_env("KEY3"));
        }

        #[tokio::test(flavor = "multi_thread")]
        async fn loads_from_env_file() {
            let container =
                TaskRunnerContainer::new_for_project("builder", "dotenv", "project").await;
            let command = container.create_command(ActionContext::default()).await;

            assert_eq!(get_env(&command, "KEY1").unwrap(), "value1");
            assert_eq!(get_env(&command, "KEY2").unwrap(), "value2"); // Not overridden by env file
            assert_eq!(get_env(&command, "KEY3").unwrap(), "value3");
        }

        #[tokio::test(flavor = "multi_thread")]
        async fn loads_from_root_env_file_and_substitutes() {
            let container =
                TaskRunnerContainer::new_for_project("builder", "dotenv", "workspace").await;

            unsafe { env::set_var("EXTERNAL", "external-value") };

            let command = container.create_command(ActionContext::default()).await;

            unsafe { env::remove_var("EXTERNAL") };

            assert_eq!(get_env(&command, "ROOT").unwrap(), "true");
            assert_eq!(get_env(&command, "BASE").unwrap(), "value");
            assert_eq!(get_env(&command, "FROM_SELF1").unwrap(), "value");
            assert_eq!(get_env(&command, "FROM_SELF2").unwrap(), "value");
            assert_eq!(get_env(&command, "FROM_SYSTEM").unwrap(), "external-value");
        }

        #[tokio::test(flavor = "multi_thread")]
        async fn can_substitute_self_from_system() {
            // Must be on the instance since its referenced during graph creation
            let bag = GlobalEnvBag::instance();
            bag.set("MYPATH", "/another/path");

            let container =
                TaskRunnerContainer::new_for_project("builder", "dotenv", "self-ref").await;
            let command = container.create_command(ActionContext::default()).await;

            bag.remove("MYPATH");

            assert_eq!(get_env(&command, "MYPATH").unwrap(), "/path:/another/path");
        }

        #[tokio::test(flavor = "multi_thread")]
        async fn doesnt_substitute_self_from_local() {
            let container =
                TaskRunnerContainer::new_for_project("builder", "dotenv", "self-ref").await;
            let command = container.create_command(ActionContext::default()).await;

            // No recursion!
            assert_eq!(get_env(&command, "MYPATH").unwrap(), "/path:");
        }

        #[tokio::test(flavor = "multi_thread")]
        async fn loads_from_multiple_env_file() {
            let container =
                TaskRunnerContainer::new_for_project("builder", "dotenv", "workspace-and-project")
                    .await;
            let command = container.create_command(ActionContext::default()).await;

            assert_eq!(get_env(&command, "KEY1").unwrap(), "value1");
            assert_eq!(get_env(&command, "KEY2").unwrap(), "value2"); // Not overridden by env file
            assert_eq!(get_env(&command, "KEY3").unwrap(), "value3");
            // shared
            assert_eq!(get_env(&command, "ROOT").unwrap(), "true");
            assert_eq!(get_env(&command, "BASE").unwrap(), "value");
            assert_eq!(get_env(&command, "FROM_SELF1").unwrap(), "value");
            assert_eq!(get_env(&command, "FROM_SELF2").unwrap(), "value");
        }

        #[tokio::test(flavor = "multi_thread")]
        async fn skips_missing_env_file() {
            let container =
                TaskRunnerContainer::new_for_project("builder", "dotenv", "missing").await;
            let command = container.create_command(ActionContext::default()).await;

            assert_eq!(get_env(&command, "KEY").unwrap(), "value");
        }

        #[tokio::test(flavor = "multi_thread")]
        async fn skips_local_env_file_in_ci() {
            let container =
                TaskRunnerContainer::new_for_project("builder", "dotenv", "local").await;
            let command = container.create_command(ActionContext::default()).await;

            if is_ci() {
                assert!(!command.contains_env("LOCAL"));
            } else {
                assert_eq!(get_env(&command, "LOCAL").unwrap(), "true");
            }
        }

        #[tokio::test(flavor = "multi_thread")]
        #[should_panic(expected = "Failed to parse env file")]
        async fn errors_invalid_env_file() {
            let container =
                TaskRunnerContainer::new_for_project("builder", "dotenv", "invalid").await;

            container.create_command(ActionContext::default()).await;
        }

        mod env_file_references {
            use super::*;

            /// Create the command twice: with the files parsed by the command builder,
            /// and with the files parsed by the task hasher, like the task runner does.
            async fn create_commands(
                files: &[&str],
                env: &[(&str, Option<&str>)],
            ) -> [(&'static str, Command); 2] {
                let names = (1..=files.len())
                    .map(|index| format!(".env.{index}"))
                    .collect::<Vec<_>>();

                let container = TaskRunnerContainer::new_with_setup(
                    "builder",
                    "dotenv",
                    "project",
                    |sandbox| {
                        for (name, content) in names.iter().zip(files) {
                            sandbox.create_file(format!("dotenv/{name}"), content);
                        }
                    },
                )
                .await;

                let mut task = container.task.as_ref().to_owned();
                task.env = env
                    .iter()
                    .map(|(key, value)| (key.to_string(), value.map(String::from)))
                    .collect();
                task.options.env_files = Some(
                    names
                        .iter()
                        .map(|name| Input::parse(name).unwrap())
                        .collect(),
                );

                let mut hasher = TaskHasher::new(
                    &container.app_context,
                    &container.project,
                    &task,
                    &container.app_context.workspace_config.hasher,
                );
                hasher.hash_inputs().await.unwrap();

                let node = create_node(&task);
                let create_builder =
                    || CommandBuilder::new(&container.app_context, &container.project, &task);

                let parsed = create_builder()
                    .build(&ActionContext::default(), &node, "abc123")
                    .await
                    .unwrap();

                let mut builder = create_builder();

                if let Some(env_files) = &hasher.env_files {
                    builder.set_env_files(env_files);
                }

                let preloaded = builder
                    .build(&ActionContext::default(), &node, "abc123")
                    .await
                    .unwrap();

                [("parsed", parsed), ("preloaded", preloaded)]
            }

            #[tokio::test(flavor = "multi_thread")]
            async fn substitutes_task_env_moon_env_and_previous_files() {
                for (label, command) in create_commands(
                    &[
                        "URL=https://${HOST}\nFIRST=one",
                        "PREV=${FIRST}\nID=${MOON_TASK_ID}\nHASH=$MOON_TASK_HASH",
                    ],
                    &[("HOST", Some("taskhost"))],
                )
                .await
                {
                    assert_eq!(
                        get_env(&command, "URL"),
                        Some("https://taskhost"),
                        "{label}"
                    );
                    assert_eq!(get_env(&command, "PREV"), Some("one"), "{label}");
                    assert_eq!(get_env(&command, "ID"), Some("project"), "{label}");
                    assert_eq!(get_env(&command, "HASH"), Some("abc123"), "{label}");
                }
            }

            #[tokio::test(flavor = "multi_thread")]
            async fn substitutes_pwd_with_working_dir() {
                for (label, command) in create_commands(&["DIR=$PWD"], &[]).await {
                    assert_eq!(
                        get_env(&command, "DIR"),
                        get_env(&command, "PWD"),
                        "{label}"
                    );
                }
            }

            #[tokio::test(flavor = "multi_thread")]
            async fn follows_precedence() {
                for (label, command) in create_commands(
                    &[
                        "TASK=first\nFILE=first\nFIRST=first",
                        "TASK=second\nFILE=second\nREFS=$TASK:$FILE:$FIRST",
                    ],
                    &[("TASK", Some("task"))],
                )
                .await
                {
                    assert_eq!(
                        get_env(&command, "REFS"),
                        Some("task:second:first"),
                        "{label}"
                    );
                    // And matches what the process receives
                    assert_eq!(get_env(&command, "TASK"), Some("task"), "{label}");
                    assert_eq!(get_env(&command, "FILE"), Some("second"), "{label}");
                    assert_eq!(get_env(&command, "FIRST"), Some("first"), "{label}");
                }
            }

            // Only the command builder knows the values of these
            #[tokio::test(flavor = "multi_thread")]
            async fn moon_env_takes_precedence_over_task_env_and_files() {
                for (files, env) in [
                    (
                        vec!["ID=$MOON_TASK_ID\nDIR=$PWD"],
                        vec![("MOON_TASK_ID", Some("fake")), ("PWD", Some("fake"))],
                    ),
                    (
                        vec!["ID=$MOON_TASK_ID\nDIR=$PWD"],
                        vec![("MOON_TASK_ID", None), ("PWD", None)],
                    ),
                    (
                        vec!["MOON_TASK_ID=fake\nPWD=fake\nID=$MOON_TASK_ID\nDIR=$PWD"],
                        vec![],
                    ),
                    (
                        vec!["MOON_TASK_ID=fake\nPWD=fake", "ID=$MOON_TASK_ID\nDIR=$PWD"],
                        vec![],
                    ),
                ] {
                    for (label, command) in create_commands(&files, &env).await {
                        assert_eq!(
                            get_env(&command, "ID"),
                            Some("project"),
                            "{label} {files:?} {env:?}"
                        );
                        assert_eq!(
                            get_env(&command, "DIR"),
                            get_env(&command, "PWD"),
                            "{label} {files:?} {env:?}"
                        );
                    }
                }
            }

            #[tokio::test(flavor = "multi_thread")]
            async fn null_task_env_only_ignores_system() {
                let bag = GlobalEnvBag::instance();
                bag.set("REF_NULL_FILE", "system");
                bag.set("REF_NULL_PREV", "system");
                bag.set("REF_NULL_UNSET", "system");

                let commands = create_commands(
                    &[
                        "REF_NULL_PREV=first",
                        "REF_NULL_FILE=second\nREFS=$REF_NULL_PREV:$REF_NULL_FILE:${REF_NULL_UNSET-none}",
                    ],
                    &[
                        ("REF_NULL_FILE", None),
                        ("REF_NULL_PREV", None),
                        ("REF_NULL_UNSET", None),
                    ],
                )
                .await;

                bag.remove("REF_NULL_FILE");
                bag.remove("REF_NULL_PREV");
                bag.remove("REF_NULL_UNSET");

                for (label, command) in commands {
                    assert_eq!(
                        get_env(&command, "REFS"),
                        Some("first:second:none"),
                        "{label}"
                    );
                }
            }

            // The last file that defines a variable wins, even when it's null
            #[tokio::test(flavor = "multi_thread")]
            async fn null_in_file_hides_previous_file() {
                for (label, command) in
                    create_commands(&["KEY=one", "KEY=null\nREF=${KEY-none}"], &[]).await
                {
                    assert_eq!(get_env(&command, "REF"), Some("none"), "{label}");
                    assert_eq!(
                        command.env.get(&OsString::from("KEY")).unwrap(),
                        &Env::Unset,
                        "{label}"
                    );
                }
            }

            #[tokio::test(flavor = "multi_thread")]
            async fn self_references_skip_previous_files() {
                let bag = GlobalEnvBag::instance();
                bag.set("REF_SELF_SYSTEM", "system");

                let commands = create_commands(
                    &[
                        "MYPATH=first",
                        "MYPATH=/path:${MYPATH}\nREF=$MYPATH\nREF_SELF_SYSTEM=/path:$REF_SELF_SYSTEM\nSYSTEM=$REF_SELF_SYSTEM",
                    ],
                    &[],
                )
                .await;

                bag.remove("REF_SELF_SYSTEM");

                for (label, command) in commands {
                    assert_eq!(get_env(&command, "MYPATH"), Some("/path:"), "{label}");
                    assert_eq!(get_env(&command, "REF"), Some("/path:"), "{label}");
                    assert_eq!(get_env(&command, "SYSTEM"), Some("/path:system"), "{label}");
                }
            }

            #[tokio::test(flavor = "multi_thread")]
            async fn supports_operators_with_empty_values() {
                for (label, command) in create_commands(
                    &[
                        "PREV=",
                        "A=${TASK-default}\nB=${TASK:-default}\nC=${TASK+alt}\nD=${TASK:+alt}\n\
                         E=${PREV-default}\nF=${PREV:-default}\nG=${PREV+alt}\nH=${PREV:+alt}",
                    ],
                    &[("TASK", Some(""))],
                )
                .await
                {
                    for (key, expected) in [
                        ("A", ""),
                        ("B", "default"),
                        ("C", "alt"),
                        ("D", ""),
                        ("E", ""),
                        ("F", "default"),
                        ("G", "alt"),
                        ("H", ""),
                    ] {
                        assert_eq!(get_env(&command, key), Some(expected), "{label} {key}");
                    }
                }
            }
        }

        mod toolchain {
            use super::*;

            #[tokio::test(flavor = "multi_thread")]
            async fn can_extend_env() {
                let container = TaskRunnerContainer::new("toolchain", "env").await;
                let command = container.create_command(ActionContext::default()).await;

                assert_eq!(get_env(&command, "EXTENDED_VAR").unwrap(), "tc-tier2");
            }

            #[tokio::test(flavor = "multi_thread")]
            async fn can_extend_env_for_script() {
                let container =
                    TaskRunnerContainer::new_for_project("toolchain", "script", "env").await;
                let command = container.create_command(ActionContext::default()).await;

                assert_eq!(get_env(&command, "EXTENDED_VAR").unwrap(), "tc-tier2");
            }

            #[tokio::test(flavor = "multi_thread")]
            async fn can_remove_env() {
                let container = TaskRunnerContainer::new("toolchain", "env-remove").await;
                let command = container.create_command(ActionContext::default()).await;

                assert_eq!(
                    *command.env.get(&OsString::from("REMOVE_VAR")).unwrap(),
                    Env::Unset
                );
            }

            #[tokio::test(flavor = "multi_thread")]
            async fn can_remove_env_for_script() {
                let container =
                    TaskRunnerContainer::new_for_project("toolchain", "script", "env-remove").await;
                let command = container.create_command(ActionContext::default()).await;

                assert_eq!(
                    *command.env.get(&OsString::from("REMOVE_VAR")).unwrap(),
                    Env::Unset
                );
            }

            #[tokio::test(flavor = "multi_thread")]
            async fn can_prepend_path() {
                let container = TaskRunnerContainer::new("toolchain", "path").await;
                let command = container.create_command(ActionContext::default()).await;

                assert_eq!(
                    command
                        .paths
                        .iter()
                        .collect::<Vec<_>>()
                        .first()
                        .unwrap()
                        .to_str()
                        .unwrap(),
                    if cfg!(windows) {
                        "\\extended\\path"
                    } else {
                        "/extended/path"
                    }
                );
            }

            #[tokio::test(flavor = "multi_thread")]
            async fn can_prepend_path_for_script() {
                let container =
                    TaskRunnerContainer::new_for_project("toolchain", "script", "path").await;
                let command = container.create_command(ActionContext::default()).await;

                assert_eq!(
                    command
                        .paths
                        .iter()
                        .collect::<Vec<_>>()
                        .first()
                        .unwrap()
                        .to_str()
                        .unwrap(),
                    if cfg!(windows) {
                        "\\extended\\path"
                    } else {
                        "/extended/path"
                    }
                );
            }
        }

        mod extension {
            use super::*;

            #[tokio::test(flavor = "multi_thread")]
            async fn can_extend_env() {
                let container = TaskRunnerContainer::new("extension", "env").await;
                let command = container.create_command(ActionContext::default()).await;

                assert_eq!(get_env(&command, "EXTENDED_VAR").unwrap(), "ext-task");
            }

            #[tokio::test(flavor = "multi_thread")]
            async fn can_extend_env_for_script() {
                let container =
                    TaskRunnerContainer::new_for_project("extension", "script", "env").await;
                let command = container.create_command(ActionContext::default()).await;

                assert_eq!(get_env(&command, "EXTENDED_VAR").unwrap(), "ext-task");
            }

            #[tokio::test(flavor = "multi_thread")]
            async fn can_remove_env() {
                let container = TaskRunnerContainer::new("extension", "env-remove").await;
                let command = container.create_command(ActionContext::default()).await;

                assert_eq!(
                    *command.env.get(&OsString::from("REMOVE_VAR")).unwrap(),
                    Env::Unset
                );
            }

            #[tokio::test(flavor = "multi_thread")]
            async fn can_remove_env_for_script() {
                let container =
                    TaskRunnerContainer::new_for_project("extension", "script", "env-remove").await;
                let command = container.create_command(ActionContext::default()).await;

                assert_eq!(
                    *command.env.get(&OsString::from("REMOVE_VAR")).unwrap(),
                    Env::Unset
                );
            }

            #[tokio::test(flavor = "multi_thread")]
            async fn can_prepend_path() {
                let container = TaskRunnerContainer::new("extension", "path").await;
                let command = container.create_command(ActionContext::default()).await;

                assert_eq!(
                    command
                        .paths
                        .iter()
                        .collect::<Vec<_>>()
                        .first()
                        .unwrap()
                        .to_str()
                        .unwrap(),
                    if cfg!(windows) {
                        "\\extended\\path"
                    } else {
                        "/extended/path"
                    }
                );
            }

            #[tokio::test(flavor = "multi_thread")]
            async fn can_prepend_path_for_script() {
                let container =
                    TaskRunnerContainer::new_for_project("extension", "script", "path").await;
                let command = container.create_command(ActionContext::default()).await;

                assert_eq!(
                    command
                        .paths
                        .iter()
                        .collect::<Vec<_>>()
                        .first()
                        .unwrap()
                        .to_str()
                        .unwrap(),
                    if cfg!(windows) {
                        "\\extended\\path"
                    } else {
                        "/extended/path"
                    }
                );
            }
        }
    }

    mod shell {
        use super::*;

        #[tokio::test(flavor = "multi_thread")]
        async fn uses_a_shell_by_default_for_system_task() {
            let container = TaskRunnerContainer::new("builder", "base").await;
            let command = container.create_command(ActionContext::default()).await;

            assert!(command.shell.is_some());
        }

        #[tokio::test(flavor = "multi_thread")]
        async fn sets_default_shell() {
            let container = TaskRunnerContainer::new("builder", "base").await;
            let command = container
                .create_command_with_config(ActionContext::default(), |task, _| {
                    task.options.shell = Some(true);
                })
                .await;

            assert!(command.shell.is_some());
        }

        #[cfg(unix)]
        #[tokio::test(flavor = "multi_thread")]
        async fn can_set_unix_shell() {
            let container = TaskRunnerContainer::new("builder", "base").await;
            let command = container
                .create_command_with_config(ActionContext::default(), |task, _| {
                    task.options.shell = Some(true);
                    task.options.unix_shell = moon_config::TaskUnixShell::Elvish;
                })
                .await;

            assert!(command.shell.unwrap().to_string().contains("elv"));
        }

        #[cfg(windows)]
        #[tokio::test(flavor = "multi_thread")]
        async fn can_set_windows_shell() {
            let container = TaskRunnerContainer::new("builder", "base").await;
            let command = container
                .create_command_with_config(ActionContext::default(), |task, _| {
                    task.options.shell = Some(true);
                    task.options.windows_shell = moon_config::TaskWindowsShell::Bash;
                })
                .await;

            assert!(command.shell.unwrap().to_string().contains("bash"));
        }
    }

    mod affected {
        use super::*;

        // Deleted files are never passed, so changed files must exist
        fn change_file(container: &TaskRunnerContainer, context: &mut ActionContext, file: &str) {
            container.sandbox.create_file(file, "");
            context.changed_files.insert(file.into());
        }

        #[tokio::test(flavor = "multi_thread")]
        async fn does_nothing_if_option_not_set() {
            let container = TaskRunnerContainer::new("builder", "base").await;
            let command = container.create_command(ActionContext::default()).await;

            assert!(get_env(&command, "MOON_AFFECTED_FILES").is_none());
        }

        #[tokio::test(flavor = "multi_thread")]
        async fn includes_changed_in_args() {
            let container = TaskRunnerContainer::new("builder", "base").await;

            let mut context = ActionContext::default();
            context.affected = Some(Affected::default());
            change_file(&container, &mut context, "project/file.txt");

            let command = container
                .create_command_with_config(context, |task, _| {
                    task.options.affected_files = Some(TaskOptionAffectedFiles {
                        pass: TaskOptionAffectedFilesPattern::Args,
                        ..Default::default()
                    });
                })
                .await;

            assert_eq!(get_args(&command), vec!["arg", "--opt", "./file.txt"]);
        }

        #[tokio::test(flavor = "multi_thread")]
        async fn includes_changed_in_args_run_from_workspace_root() {
            let container = TaskRunnerContainer::new("builder", "base").await;

            let mut context = ActionContext::default();
            context.affected = Some(Affected::default());
            change_file(&container, &mut context, "project/file.txt");

            let command = container
                .create_command_with_config(context, |task, _| {
                    task.options.affected_files = Some(TaskOptionAffectedFiles {
                        pass: TaskOptionAffectedFilesPattern::Args,
                        ..Default::default()
                    });
                    task.options.run_from_workspace_root = true;
                })
                .await;

            assert_eq!(
                get_args(&command),
                vec!["arg", "--opt", "./project/file.txt"]
            );
        }

        #[tokio::test(flavor = "multi_thread")]
        async fn fallsback_to_dot_in_args_when_no_match() {
            let container = TaskRunnerContainer::new("builder", "base").await;

            let mut context = ActionContext::default();
            context.affected = Some(Affected::default());
            context.changed_files.insert("project/other.txt".into());

            let command = container
                .create_command_with_config(context, |task, _| {
                    task.options.affected_files = Some(TaskOptionAffectedFiles {
                        pass: TaskOptionAffectedFilesPattern::Args,
                        pass_dot_when_no_results: true,
                        ..Default::default()
                    });
                })
                .await;

            assert_eq!(get_args(&command), vec!["arg", "--opt", "."]);
        }

        #[tokio::test(flavor = "multi_thread")]
        async fn doesnt_fallback_to_dot_in_args_when_no_match_and_configured() {
            let container = TaskRunnerContainer::new("builder", "base").await;

            let mut context = ActionContext::default();
            context.affected = Some(Affected::default());
            context.changed_files.insert("project/other.txt".into());

            let command = container
                .create_command_with_config(context, |task, _| {
                    task.options.affected_files = Some(TaskOptionAffectedFiles {
                        pass: TaskOptionAffectedFilesPattern::Args,
                        pass_dot_when_no_results: false,
                        ..Default::default()
                    });
                })
                .await;

            assert_eq!(get_args(&command), vec!["arg", "--opt"]);
        }

        #[tokio::test(flavor = "multi_thread")]
        async fn includes_changed_in_env() {
            let container = TaskRunnerContainer::new("builder", "base").await;

            let mut context = ActionContext::default();
            context.affected = Some(Affected::default());
            change_file(&container, &mut context, "project/file.txt");

            let command = container
                .create_command_with_config(context, |task, _| {
                    task.options.affected_files = Some(TaskOptionAffectedFiles {
                        pass: TaskOptionAffectedFilesPattern::Env,
                        ..Default::default()
                    });
                })
                .await;

            assert_eq!(
                get_env(&command, "MOON_AFFECTED_FILES").unwrap(),
                "file.txt"
            );
        }

        #[tokio::test(flavor = "multi_thread")]
        async fn fallsback_to_dot_in_env_when_no_match() {
            let container = TaskRunnerContainer::new("builder", "base").await;

            let mut context = ActionContext::default();
            context.affected = Some(Affected::default());
            context.changed_files.insert("project/other.txt".into());

            let command = container
                .create_command_with_config(context, |task, _| {
                    task.options.affected_files = Some(TaskOptionAffectedFiles {
                        pass: TaskOptionAffectedFilesPattern::Env,
                        pass_dot_when_no_results: true,
                        ..Default::default()
                    });
                })
                .await;

            assert_eq!(get_env(&command, "MOON_AFFECTED_FILES").unwrap(), ".");
        }

        #[tokio::test(flavor = "multi_thread")]
        async fn doesnt_fallback_to_dot_in_env_when_no_match_and_configured() {
            let container = TaskRunnerContainer::new("builder", "base").await;

            let mut context = ActionContext::default();
            context.affected = Some(Affected::default());
            context.changed_files.insert("project/other.txt".into());

            let command = container
                .create_command_with_config(context, |task, _| {
                    task.options.affected_files = Some(TaskOptionAffectedFiles {
                        pass: TaskOptionAffectedFilesPattern::Env,
                        pass_dot_when_no_results: false,
                        ..Default::default()
                    });
                })
                .await;

            assert_eq!(get_env(&command, "MOON_AFFECTED_FILES").unwrap(), "");
        }

        #[tokio::test(flavor = "multi_thread")]
        async fn can_use_inputs_directly_when_not_affected() {
            let container = TaskRunnerContainer::new("builder", "base").await;
            let command = container
                .create_command_with_config(ActionContext::default(), |task, _| {
                    task.options.affected_files = Some(TaskOptionAffectedFiles {
                        pass: TaskOptionAffectedFilesPattern::Args,
                        pass_inputs_when_no_match: true,
                        ..Default::default()
                    });
                })
                .await;

            assert_eq!(get_args(&command), vec!["arg", "--opt", "./input.txt"]);
        }

        // https://github.com/titon/moon/issues/2517
        mod vcs_ignored_inputs {
            use super::*;

            async fn create_args(ignore: &str, inputs: &str, files: &[&str]) -> Vec<String> {
                let container =
                    TaskRunnerContainer::new_with_setup("builder", "project", "base", |sandbox| {
                        sandbox.create_file(".gitignore", ignore);
                        sandbox.create_file(
                            "project/moon.yml",
                            format!(
                                "tasks:\n  base:\n    command: build\n    toolchain: system\n    inputs: {inputs}\n"
                            ),
                        );
                        sandbox.enable_git();

                        for file in files {
                            sandbox.create_file(file, "");
                        }
                    })
                    .await;

                let command = container
                    .create_command_with_config(ActionContext::default(), |task, _| {
                        task.options.affected_files = Some(TaskOptionAffectedFiles {
                            pass: TaskOptionAffectedFilesPattern::Enabled(true),
                            pass_inputs_when_no_match: true,
                            pass_dot_when_no_results: true,
                            ..Default::default()
                        });
                    })
                    .await;

                let args = get_args(&command);

                // The environment variable contains the same files
                assert_eq!(
                    env::split_paths(get_env(&command, "MOON_AFFECTED_FILES").unwrap())
                        .map(|path| path.to_str().unwrap().replace("./", ""))
                        .collect::<Vec<_>>(),
                    args.iter()
                        .map(|arg| arg.replace("./", ""))
                        .collect::<Vec<_>>(),
                );

                args.into_iter().map(|arg| arg.to_owned()).collect()
            }

            #[tokio::test(flavor = "multi_thread")]
            async fn doesnt_pass_files_matched_by_globs() {
                let args = create_args(
                    "dist/\n*.gen.txt\n",
                    "['**/*.txt']",
                    &[
                        "project/dist/nested/out.txt",
                        "project/src/a.gen.txt",
                        // Untracked, but not ignored
                        "project/src/a.txt",
                    ],
                )
                .await;

                assert_eq!(args, ["./input.txt", "./src/a.txt"]);
            }

            #[tokio::test(flavor = "multi_thread")]
            async fn passes_explicit_files() {
                let args = create_args(
                    "dist/\n*.gen.txt\n",
                    "['*.txt', 'a.gen.txt', 'dist/out.txt']",
                    &[
                        "project/a.gen.txt",
                        "project/b.gen.txt",
                        "project/dist/out.txt",
                    ],
                )
                .await;

                assert_eq!(args, ["./a.gen.txt", "./dist/out.txt", "./input.txt"]);
            }

            #[tokio::test(flavor = "multi_thread")]
            async fn doesnt_pass_affected_only_files_matched_by_globs() {
                let args = create_args(
                    "*.gen.txt\n",
                    "['*.txt', 'file://a.gen.txt?affectedOnly']",
                    &["project/a.gen.txt"],
                )
                .await;

                assert_eq!(args, ["./input.txt"]);
            }

            #[tokio::test(flavor = "multi_thread")]
            async fn passes_dot_if_every_file_is_ignored() {
                let args = create_args("dist/\n", "['dist/**/*']", &["project/dist/out.txt"]).await;

                assert_eq!(args, ["."]);
            }
        }

        #[tokio::test(flavor = "multi_thread")]
        async fn can_ignore_project_boundary() {
            let container = TaskRunnerContainer::new("builder", "base").await;

            let mut context = ActionContext::default();
            context.affected = Some(Affected::default());
            context.changed_files.insert("project/input.txt".into());
            change_file(&container, &mut context, "shared/config.json");

            let command = container
                .create_command_with_config(context, |task, _| {
                    task.options.affected_files = Some(TaskOptionAffectedFiles {
                        pass: TaskOptionAffectedFilesPattern::Args,
                        ignore_project_boundary: true,
                        ..Default::default()
                    });
                })
                .await;

            assert_eq!(
                get_args(&command),
                vec!["arg", "--opt", "./input.txt", "../shared/config.json"]
            );
        }

        #[tokio::test(flavor = "multi_thread")]
        async fn can_filter_affected_list() {
            let container = TaskRunnerContainer::new("builder", "base").await;

            let mut context = ActionContext::default();
            context.affected = Some(Affected::default());
            context.changed_files.insert("project/input.txt".into());
            change_file(&container, &mut context, "project/file.json");

            let command = container
                .create_command_with_config(context, |task, _| {
                    task.options.affected_files = Some(TaskOptionAffectedFiles {
                        pass: TaskOptionAffectedFilesPattern::Args,
                        filter: vec!["**/*.json".into()],
                        ..Default::default()
                    });
                })
                .await;

            assert_eq!(get_args(&command), vec!["arg", "--opt", "./file.json"]);
        }

        #[tokio::test(flavor = "multi_thread")]
        async fn can_filter_affected_list_and_ignore_project_boundary() {
            let container = TaskRunnerContainer::new("builder", "base").await;

            let mut context = ActionContext::default();
            context.affected = Some(Affected::default());
            context.changed_files.insert("project/input.txt".into());
            change_file(&container, &mut context, "project/file.json");
            change_file(&container, &mut context, "shared/config.json");

            let command = container
                .create_command_with_config(context, |task, _| {
                    task.options.affected_files = Some(TaskOptionAffectedFiles {
                        pass: TaskOptionAffectedFilesPattern::Args,
                        filter: vec!["**/*.json".into()],
                        ignore_project_boundary: true,
                        ..Default::default()
                    });
                })
                .await;

            assert_eq!(
                get_args(&command),
                vec!["arg", "--opt", "./file.json", "../shared/config.json"]
            );
        }

        #[tokio::test(flavor = "multi_thread")]
        async fn quotes_files_with_special_chars() {
            let container = TaskRunnerContainer::new("builder", "base").await;

            let mut context = ActionContext::default();
            context.affected = Some(Affected::default());
            change_file(&container, &mut context, "project/file.txt");
            change_file(&container, &mut context, "project/routes/[id].ts");
            change_file(&container, &mut context, "project/routes/$slug.tsx");
            change_file(&container, &mut context, "project/routes/+page.svelte");

            // Windows doesn't allow `*` in file names
            if cfg!(unix) {
                change_file(&container, &mut context, "project/routes/*.ts");
            }

            let command = container
                .create_command_with_config(context, |task, _| {
                    task.options.affected_files = Some(TaskOptionAffectedFiles {
                        pass: TaskOptionAffectedFilesPattern::Args,
                        ..Default::default()
                    });
                })
                .await;

            let mut expected = vec![
                "arg",
                "--opt",
                "./file.txt",
                "\"./routes/$slug.tsx\"",
                "\"./routes/+page.svelte\"",
                "\"./routes/[id].ts\"",
            ];

            if cfg!(unix) {
                expected.insert(4, "\"./routes/*.ts\"");
            }

            assert_eq!(get_args(&command), expected);
        }

        #[tokio::test(flavor = "multi_thread")]
        async fn excludes_deleted_files() {
            let container = TaskRunnerContainer::new("builder", "base").await;

            let mut context = ActionContext::default();
            context.affected = Some(Affected::default());
            change_file(&container, &mut context, "project/file.txt");

            // Matches the `file.*` input, but no longer exists
            context.changed_files.insert("project/file.md".into());

            let command = container
                .create_command_with_config(context, |task, _| {
                    task.options.affected_files = Some(TaskOptionAffectedFiles {
                        pass: TaskOptionAffectedFilesPattern::Enabled(true),
                        ..Default::default()
                    });
                })
                .await;

            assert_eq!(get_args(&command), vec!["arg", "--opt", "./file.txt"]);
            assert_eq!(
                get_env(&command, "MOON_AFFECTED_FILES").unwrap(),
                "file.txt"
            );
        }

        #[tokio::test(flavor = "multi_thread")]
        async fn fallsback_to_dot_when_only_deleted_files() {
            let container = TaskRunnerContainer::new("builder", "base").await;

            let mut context = ActionContext::default();
            context.affected = Some(Affected::default());
            context.changed_files.insert("project/file.md".into());

            let command = container
                .create_command_with_config(context, |task, _| {
                    task.options.affected_files = Some(TaskOptionAffectedFiles {
                        pass: TaskOptionAffectedFilesPattern::Args,
                        pass_dot_when_no_results: true,
                        ..Default::default()
                    });
                })
                .await;

            assert_eq!(get_args(&command), vec!["arg", "--opt", "."]);
        }
    }

    mod process {
        use super::*;

        #[tokio::test(flavor = "multi_thread")]
        async fn contains_the_process_tree() {
            let container = TaskRunnerContainer::new("builder", "base").await;
            let command = container.create_command(ActionContext::default()).await;

            assert!(command.contain_tree);
            assert!(command.should_contain_tree());
            assert_eq!(command.stdin, StdinMode::Null);
        }

        #[tokio::test(flavor = "multi_thread")]
        async fn inherits_stdin_when_task_is_interactive() {
            let container = TaskRunnerContainer::new("builder", "base").await;
            let command = container
                .create_command_with_config(ActionContext::default(), |task, _| {
                    task.options.interactive = true;
                })
                .await;

            assert_eq!(command.stdin, StdinMode::Inherit);

            // Reading the terminal would stop a contained child
            if cfg!(unix) {
                assert!(!command.should_contain_tree());
            }
        }

        #[tokio::test(flavor = "multi_thread")]
        async fn inherits_stdin_when_node_is_interactive() {
            let container = TaskRunnerContainer::new("builder", "base").await;
            let command = container
                .create_command_with_config(ActionContext::default(), |_, node| {
                    if let ActionNode::RunTask(inner) = node {
                        inner.interactive = true;
                    }
                })
                .await;

            assert_eq!(command.stdin, StdinMode::Inherit);
        }

        #[tokio::test(flavor = "multi_thread")]
        async fn contains_the_process_tree_of_checks() {
            let container = TaskRunnerContainer::new("builder", "base").await;
            let check = TaskCheck::Requirement(TaskCheckRequirementConfig {
                script: "which cargo".into(),
            });
            let command = container.create_check_command(&check).await;

            assert!(command.contain_tree);
            assert_eq!(command.stdin, StdinMode::Null);
        }
    }

    mod checks {
        use super::*;

        #[tokio::test(flavor = "multi_thread")]
        async fn sets_cwd_to_project_root() {
            let container = TaskRunnerContainer::new("builder", "base").await;
            let check = TaskCheck::Requirement(TaskCheckRequirementConfig {
                script: "which cargo".into(),
            });
            let command = container.create_check_command(&check).await;

            assert_eq!(
                command.cwd.as_deref(),
                Some(container.sandbox.path().join("project").as_os_str())
            );
        }

        #[tokio::test(flavor = "multi_thread")]
        async fn sets_script_as_executable() {
            let container = TaskRunnerContainer::new("builder", "base").await;
            let check = TaskCheck::Requirement(TaskCheckRequirementConfig {
                script: "which cargo".into(),
            });
            let command = container.create_check_command(&check).await;

            assert!(matches!(command.exe, Executable::Script(_)));
            assert_eq!(command.exe.as_os_str(), "which cargo");
        }

        #[tokio::test(flavor = "multi_thread")]
        async fn condition_sets_script() {
            let container = TaskRunnerContainer::new("builder", "base").await;
            let check = TaskCheck::Condition(TaskCheckConditionConfig {
                script: "test -f dist/index.js".into(),
            });
            let command = container.create_check_command(&check).await;

            assert!(matches!(command.exe, Executable::Script(_)));
            assert_eq!(command.exe.as_os_str(), "test -f dist/index.js");
        }

        #[tokio::test(flavor = "multi_thread")]
        async fn fingerprint_sets_script() {
            let container = TaskRunnerContainer::new("builder", "base").await;
            let check = TaskCheck::Fingerprint(TaskCheckFingerprintConfig {
                script: "rustc --version".into(),
                hash: TaskCheckFingerprint::Stdout,
            });
            let command = container.create_check_command(&check).await;

            assert!(matches!(command.exe, Executable::Script(_)));
            assert_eq!(command.exe.as_os_str(), "rustc --version");
        }

        #[tokio::test(flavor = "multi_thread")]
        async fn does_not_error_on_nonzero() {
            let container = TaskRunnerContainer::new("builder", "base").await;
            let check = TaskCheck::Requirement(TaskCheckRequirementConfig {
                script: "which cargo".into(),
            });
            let command = container.create_check_command(&check).await;

            assert!(!command.error_on_nonzero);
        }

        #[tokio::test(flavor = "multi_thread")]
        async fn forces_shell() {
            let container = TaskRunnerContainer::new("builder", "base").await;
            let check = TaskCheck::Requirement(TaskCheckRequirementConfig {
                script: "which cargo".into(),
            });
            let command = container.create_check_command(&check).await;

            assert!(command.shell.is_some());
        }

        #[tokio::test(flavor = "multi_thread")]
        async fn does_not_inherit_task_args() {
            let container = TaskRunnerContainer::new("builder", "base").await;
            let check = TaskCheck::Requirement(TaskCheckRequirementConfig {
                script: "which cargo".into(),
            });
            let command = container.create_check_command(&check).await;

            assert!(command.args.is_empty());
        }

        #[tokio::test(flavor = "multi_thread")]
        async fn does_not_inherit_task_env() {
            let container = TaskRunnerContainer::new("builder", "base").await;
            let check = TaskCheck::Requirement(TaskCheckRequirementConfig {
                script: "which cargo".into(),
            });
            let command = container.create_check_command(&check).await;

            assert!(get_env(&command, "KEY").is_none());
        }

        #[tokio::test(flavor = "multi_thread")]
        async fn does_not_set_moon_env_vars() {
            let container = TaskRunnerContainer::new("builder", "base").await;
            let check = TaskCheck::Requirement(TaskCheckRequirementConfig {
                script: "which cargo".into(),
            });
            let command = container.create_check_command(&check).await;

            assert!(get_env(&command, "MOON_PROJECT_ID").is_none());
            assert!(get_env(&command, "MOON_TASK_ID").is_none());
            assert!(get_env(&command, "MOON_TASK_HASH").is_none());
        }
    }

    mod proto {
        use super::*;

        #[tokio::test(flavor = "multi_thread")]
        async fn inherits_proto_env_vars() {
            let container = TaskRunnerContainer::new("toolchain", "base").await;
            let command = container.create_command(ActionContext::default()).await;

            assert_eq!(get_env(&command, "PROTO_AUTO_INSTALL").unwrap(), "false");
        }

        // Note: These require a real proto tool to function correctly,
        // and our local test plugins don't implement enough APIs!
        //
        // #[tokio::test(flavor = "multi_thread")]
        // async fn inherits_proto_paths() {
        //     let container = TaskRunnerContainer::new("toolchain", "with-version").await;
        //     let command = container.create_command(ActionContext::default()).await;

        //     assert!(
        //         command
        //             .paths_before
        //             .iter()
        //             .any(|path| path.to_str().unwrap().contains(if cfg!(windows) {
        //                 ".proto\\tools\\proto"
        //             } else {
        //                 ".proto/tools/proto"
        //             }))
        //     );
        // }

        // #[tokio::test(flavor = "multi_thread")]
        // async fn doesnt_inherit_proto_paths_if_no_toolchain() {
        //     let container = TaskRunnerContainer::new("toolchain", "base").await;
        //     let command = container.create_command(ActionContext::default()).await;

        //     assert!(
        //         !command
        //             .paths_before
        //             .iter()
        //             .any(|path| path.to_str().unwrap().contains(if cfg!(windows) {
        //                 ".proto\\tools\\proto"
        //             } else {
        //                 ".proto/tools/proto"
        //             }))
        //     );
        // }

        #[tokio::test(flavor = "multi_thread")]
        async fn doesnt_inherit_proto_paths_if_disabled() {
            let container = TaskRunnerContainer::new("toolchain", "base").await;
            container
                .env_bag
                .set("MOON_TOOLCHAIN_FORCE_GLOBALS", "true");

            let command = container.create_command(ActionContext::default()).await;

            container.env_bag.remove("MOON_TOOLCHAIN_FORCE_GLOBALS");

            assert!(
                !command
                    .paths
                    .iter()
                    .any(|path| path.to_str().unwrap().contains(if cfg!(windows) {
                        ".proto\\tools\\proto"
                    } else {
                        ".proto/tools/proto"
                    }))
            );
        }

        #[tokio::test(flavor = "multi_thread")]
        async fn inherits_proto_tool_version() {
            let container = TaskRunnerContainer::new("toolchain", "with-version").await;
            let command = container.create_command(ActionContext::default()).await;

            assert_eq!(
                get_env(&command, "PROTO_TC_TIER3_VERSION").unwrap(),
                "1.2.3"
            );
        }

        #[tokio::test(flavor = "multi_thread")]
        async fn doesnt_inherit_proto_tool_version_if_disabled() {
            let container = TaskRunnerContainer::new("toolchain", "with-version").await;
            container
                .env_bag
                .set("MOON_TOOLCHAIN_FORCE_GLOBALS", "true");

            let command = container.create_command(ActionContext::default()).await;

            container.env_bag.remove("MOON_TOOLCHAIN_FORCE_GLOBALS");

            assert!(get_env(&command, "PROTO_TC_TIER3_VERSION").is_none());
        }

        #[tokio::test(flavor = "multi_thread")]
        async fn doesnt_inherit_proto_tool_version_if_disabled_by_id() {
            let container = TaskRunnerContainer::new("toolchain", "with-version").await;
            container
                .env_bag
                .set("MOON_TOOLCHAIN_FORCE_GLOBALS", "tc-tier3");

            let command = container.create_command(ActionContext::default()).await;

            container.env_bag.remove("MOON_TOOLCHAIN_FORCE_GLOBALS");

            assert!(get_env(&command, "PROTO_TC_TIER3_VERSION").is_none());
        }

        #[tokio::test(flavor = "multi_thread")]
        async fn inherits_proto_tool_version_project_override() {
            let container = TaskRunnerContainer::new("toolchain", "base").await;
            let command = container.create_command(ActionContext::default()).await;

            assert_eq!(
                get_env(&command, "PROTO_TC_TIER1_VERSION").unwrap(),
                "4.5.6"
            );
        }

        #[tokio::test(flavor = "multi_thread")]
        async fn reuses_preloaded_env_files_without_rereading() {
            let container = TaskRunnerContainer::new("builder", "base").await;
            let mut preloaded = moon_env_var::DotEnvVars::default();
            preloaded.insert("PRELOADED_VAR".into(), Some("reused".into()));

            let mut builder = moon_task_runner::command_builder::CommandBuilder::new(
                &container.app_context,
                &container.project,
                &container.task,
            );
            builder.set_env_bag(&container.env_bag);
            builder.set_env_files(&preloaded);

            let node = container.create_action_node();
            let command = builder
                .build(&ActionContext::default(), &node, "hash")
                .await
                .unwrap();

            assert_eq!(get_env(&command, "PRELOADED_VAR").unwrap(), "reused");
        }
    }
}
