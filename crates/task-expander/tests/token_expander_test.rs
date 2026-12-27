mod utils;

use moon_common::Id;
use moon_common::path::{self, WorkspaceRelativeGlob, WorkspaceRelativePathBuf};
use moon_config::{
    EnvMap, FileGroupInput, FileGroupInputFormat, Input, LanguageType, LayerType, Output,
    test_utils::*,
};
use moon_env_var::GlobalEnvBag;
use moon_project::{FileGroup, Project};
use moon_task::{TaskFileInput, TaskGlobInput};
use moon_task_expander::{ExpandedResult, TokenExpander};
use rustc_hash::{FxHashMap, FxHashSet};
use starbase_sandbox::{create_empty_sandbox, create_sandbox, predicates::prelude::*};
use std::borrow::Cow;
use std::env;
use std::path::Path;
use utils::*;

mod token_expander {
    use super::*;

    #[test]
    #[should_panic(expected = "Unknown token @unknown(id).")]
    fn errors_for_unknown_token_func() {
        let sandbox = create_empty_sandbox();
        let project_graph = create_project_graph([]);
        let project = create_project(sandbox.path());
        let task = create_task();
        let context = create_context(sandbox.path());
        let expander = TokenExpander::new(&project_graph, &project, &context);

        expander.replace_function(&task, "@unknown(id)").unwrap();
    }

    #[test]
    #[should_panic(expected = "Unknown file group unknown for project project.")]
    fn errors_for_unknown_file_group() {
        let sandbox = create_empty_sandbox();
        let project_graph = create_project_graph([]);
        let project = create_project(sandbox.path());
        let task = create_task();
        let context = create_context(sandbox.path());
        let expander = TokenExpander::new(&project_graph, &project, &context);

        expander.replace_function(&task, "@files(unknown)").unwrap();
    }

    #[test]
    #[should_panic(
        expected = "Token @in(str) in task project:task received an invalid type for index"
    )]
    fn errors_for_invalid_in_index_type() {
        let sandbox = create_empty_sandbox();
        let project_graph = create_project_graph([]);
        let project = create_project(sandbox.path());
        let task = create_task();
        let context = create_context(sandbox.path());
        let expander = TokenExpander::new(&project_graph, &project, &context);

        expander.replace_function(&task, "@in(str)").unwrap();
    }

    #[test]
    #[should_panic(expected = "Input index 10 does not exist for token @in(10)")]
    fn errors_for_invalid_in_index() {
        let sandbox = create_empty_sandbox();
        let project_graph = create_project_graph([]);
        let project = create_project(sandbox.path());
        let task = create_task();
        let context = create_context(sandbox.path());
        let expander = TokenExpander::new(&project_graph, &project, &context);

        expander.replace_function(&task, "@in(10)").unwrap();
    }

    #[test]
    #[should_panic(
        expected = "Token @out(str) in task project:task received an invalid type for index"
    )]
    fn errors_for_invalid_out_index_type() {
        let sandbox = create_empty_sandbox();
        let project_graph = create_project_graph([]);
        let project = create_project(sandbox.path());
        let task = create_task();
        let context = create_context(sandbox.path());
        let expander = TokenExpander::new(&project_graph, &project, &context);

        expander.replace_function(&task, "@out(str)").unwrap();
    }

    #[test]
    #[should_panic(expected = "Output index 10 does not exist for token @out(10)")]
    fn errors_for_invalid_out_index() {
        let sandbox = create_empty_sandbox();
        let project_graph = create_project_graph([]);
        let project = create_project(sandbox.path());
        let task = create_task();
        let context = create_context(sandbox.path());
        let expander = TokenExpander::new(&project_graph, &project, &context);

        expander.replace_function(&task, "@out(10)").unwrap();
    }

    mod funcs {
        use super::*;

        #[test]
        fn in_can_ref_other_token_funcs() {
            let sandbox = create_empty_sandbox();
            let project_graph = create_project_graph([]);
            let project = create_project(sandbox.path());
            let mut task = create_task();
            task.inputs.push(Input::TokenFunc("@globs(all)".into()));

            let context = create_context(sandbox.path());
            let expander = TokenExpander::new(&project_graph, &project, &context);

            let result = expander.replace_function(&task, "@in(0)").unwrap();

            assert_eq!(
                result.globs,
                [
                    WorkspaceRelativeGlob::from("project/source/*.md"),
                    WorkspaceRelativeGlob::from("project/source/**/*.json"),
                    WorkspaceRelativeGlob::from("!project/source/node_modules/**/*")
                ]
            );
        }

        #[test]
        #[should_panic(expected = "Unknown file group unknown")]
        fn errors_if_in_refs_invalid_group() {
            let sandbox = create_empty_sandbox();
            let project_graph = create_project_graph([]);
            let project = create_project(sandbox.path());
            let mut task = create_task();
            task.inputs.push(Input::TokenFunc("@globs(unknown)".into()));

            let context = create_context(sandbox.path());
            let expander = TokenExpander::new(&project_graph, &project, &context);

            expander.replace_function(&task, "@in(0)").unwrap();
        }

        #[test]
        fn out_can_ref_other_token_funcs() {
            let sandbox = create_empty_sandbox();
            let project_graph = create_project_graph([]);
            let project = create_project(sandbox.path());
            let mut task = create_task();
            task.outputs.push(Output::TokenFunc("@globs(all)".into()));

            let context = create_context(sandbox.path());
            let expander = TokenExpander::new(&project_graph, &project, &context);

            let result = expander.replace_function(&task, "@out(0)").unwrap();

            assert_eq!(
                result.globs,
                [
                    WorkspaceRelativeGlob::from("project/source/*.md"),
                    WorkspaceRelativeGlob::from("project/source/**/*.json"),
                    WorkspaceRelativeGlob::from("!project/source/node_modules/**/*")
                ]
            );
        }

        #[test]
        #[should_panic(expected = "Unknown file group unknown")]
        fn errors_if_out_refs_invalid_group() {
            let sandbox = create_empty_sandbox();
            let project_graph = create_project_graph([]);
            let project = create_project(sandbox.path());
            let mut task = create_task();
            task.outputs
                .push(Output::TokenFunc("@globs(unknown)".into()));

            let context = create_context(sandbox.path());
            let expander = TokenExpander::new(&project_graph, &project, &context);

            expander.replace_function(&task, "@out(0)").unwrap();
        }

        #[test]
        fn meta_refs_native_metadata() {
            let sandbox = create_empty_sandbox();
            let project_graph = create_project_graph([]);
            let mut project = create_project(sandbox.path());

            let metadata = project.config.project.get_or_insert(Default::default());

            metadata.title = Some("name".into());
            metadata.description = Some("description".into());
            metadata.channel = Some("#channel".into());
            metadata.owner = Some("owner".into());
            metadata.maintainers.push("user1".into());
            metadata.maintainers.push("user2".into());

            let task = create_task();
            let context = create_context(sandbox.path());
            let expander = TokenExpander::new(&project_graph, &project, &context);

            let get_value = |token: &str| {
                expander
                    .replace_function(&task, token)
                    .unwrap()
                    .value
                    .unwrap()
            };

            assert_eq!(get_value("@meta(name)"), "name");
            assert_eq!(get_value("@meta(description)"), "description");
            assert_eq!(get_value("@meta(channel)"), "#channel");
            assert_eq!(get_value("@meta(owner)"), "owner");
            assert_eq!(get_value("@meta(maintainers)"), "user1,user2");
        }

        #[test]
        fn meta_refs_custom_metadata() {
            use starbase_utils::json::JsonValue;

            let sandbox = create_empty_sandbox();
            let project_graph = create_project_graph([]);
            let mut project = create_project(sandbox.path());

            let metadata = project.config.project.get_or_insert(Default::default());

            metadata.title = Some("name".into());
            metadata
                .metadata
                .insert("name".into(), JsonValue::String("custom-name".into()));
            metadata
                .metadata
                .insert("string".into(), JsonValue::String("custom".into()));
            metadata.metadata.insert(
                "list".into(),
                JsonValue::Array(vec![
                    JsonValue::String("item".into()),
                    JsonValue::Bool(true),
                ]),
            );

            let task = create_task();
            let context = create_context(sandbox.path());
            let expander = TokenExpander::new(&project_graph, &project, &context);

            let get_value = |token: &str| {
                expander
                    .replace_function(&task, token)
                    .unwrap()
                    .value
                    .unwrap()
            };

            assert_eq!(get_value("@meta(name)"), "name");
            assert_eq!(get_value("@meta(string)"), "\"custom\"");
            assert_eq!(get_value("@meta(list)"), "[\"item\",true]");
        }
    }

    mod vars {
        use super::*;
        use env::consts;

        #[test]
        fn replaces_variables() {
            let sandbox = create_empty_sandbox();
            let project_graph = create_project_graph([]);
            let mut project = create_project(sandbox.path());
            project.layer = LayerType::Library;
            project.language = LanguageType::JavaScript;

            let task = create_task();

            let context = create_context(sandbox.path());
            let expander = TokenExpander::new(&project_graph, &project, &context);

            assert_eq!(
                expander
                    .replace_variable(&task, Cow::Borrowed("$language"))
                    .unwrap(),
                "javascript"
            );
            assert_eq!(
                expander
                    .replace_variable(&task, Cow::Borrowed("$project"))
                    .unwrap(),
                "project"
            );
            assert_eq!(
                expander
                    .replace_variable(&task, Cow::Borrowed("$projectAlias"))
                    .unwrap(),
                ""
            );
            assert_eq!(
                expander
                    .replace_variable(&task, Cow::Borrowed("$projectSource"))
                    .unwrap(),
                "project/source"
            );
            assert_eq!(
                expander
                    .replace_variable(&task, Cow::Borrowed("$projectRoot"))
                    .unwrap(),
                path::to_string(&project.root).unwrap()
            );
            assert_eq!(
                expander
                    .replace_variable(&task, Cow::Borrowed("$projectLayer"))
                    .unwrap(),
                "library"
            );
            assert_eq!(
                expander
                    .replace_variable(&task, Cow::Borrowed("$target"))
                    .unwrap(),
                "project:task"
            );
            assert_eq!(
                expander
                    .replace_variable(&task, Cow::Borrowed("$task"))
                    .unwrap(),
                "task"
            );
            assert_eq!(
                expander
                    .replace_variable(&task, Cow::Borrowed("$taskToolchain"))
                    .unwrap(),
                "system"
            );
            assert_eq!(
                expander
                    .replace_variable(&task, Cow::Borrowed("$taskType"))
                    .unwrap(),
                "test"
            );
            assert_eq!(
                expander
                    .replace_variable(&task, Cow::Borrowed("$workingDir"))
                    .unwrap(),
                path::to_string(sandbox.path()).unwrap()
            );
            assert_eq!(
                expander
                    .replace_variable(&task, Cow::Borrowed("$workspaceRoot"))
                    .unwrap(),
                path::to_string(sandbox.path()).unwrap()
            );

            assert!(
                predicate::str::is_match("[0-9]{4}-[0-9]{2}-[0-9]{2}")
                    .unwrap()
                    .eval(
                        &expander
                            .replace_variable(&task, Cow::Borrowed("$date"))
                            .unwrap()
                    )
            );

            assert!(
                predicate::str::is_match("[0-9]{2}:[0-9]{2}:[0-9]{2}")
                    .unwrap()
                    .eval(
                        &expander
                            .replace_variable(&task, Cow::Borrowed("$time"))
                            .unwrap()
                    )
            );

            assert!(
                predicate::str::is_match("[0-9]{4}-[0-9]{2}-[0-9]{2}_[0-9]{2}:[0-9]{2}:[0-9]{2}")
                    .unwrap()
                    .eval(
                        &expander
                            .replace_variable(&task, Cow::Borrowed("$datetime"))
                            .unwrap()
                    )
            );

            assert!(
                predicate::str::is_match("[0-9]{10}").unwrap().eval(
                    &expander
                        .replace_variable(&task, Cow::Borrowed("$timestamp"))
                        .unwrap()
                )
            );

            assert_eq!(
                expander
                    .replace_variable(&task, Cow::Borrowed("$arch"))
                    .unwrap(),
                consts::ARCH
            );
            assert_eq!(
                expander
                    .replace_variable(&task, Cow::Borrowed("$os"))
                    .unwrap(),
                consts::OS
            );
            assert_eq!(
                expander
                    .replace_variable(&task, Cow::Borrowed("$osFamily"))
                    .unwrap(),
                consts::FAMILY
            );

            assert_eq!(
                expander
                    .replace_variable(&task, Cow::Borrowed("$vcsBranch"))
                    .unwrap(),
                "master"
            );
            assert_eq!(
                expander
                    .replace_variable(&task, Cow::Borrowed("$vcsRepository"))
                    .unwrap(),
                "moonrepo/moon"
            );
            assert_eq!(
                expander
                    .replace_variable(&task, Cow::Borrowed("$vcsRevision"))
                    .unwrap(),
                "abcd1234"
            );
        }

        #[test]
        fn replaces_variable_at_different_positions() {
            let sandbox = create_empty_sandbox();
            let project_graph = create_project_graph([]);
            let mut project = create_project(sandbox.path());
            project.language = LanguageType::JavaScript;
            let task = create_task();

            let context = create_context(sandbox.path());
            let expander = TokenExpander::new(&project_graph, &project, &context);

            assert_eq!(
                expander
                    .replace_variable(&task, Cow::Borrowed("$language"))
                    .unwrap(),
                "javascript"
            );
            assert_eq!(
                expander
                    .replace_variable(&task, Cow::Borrowed("$language/before"))
                    .unwrap(),
                "javascript/before"
            );
            assert_eq!(
                expander
                    .replace_variable(&task, Cow::Borrowed("after/$language"))
                    .unwrap(),
                "after/javascript"
            );
            assert_eq!(
                expander
                    .replace_variable(&task, Cow::Borrowed("in/$language/between"))
                    .unwrap(),
                "in/javascript/between"
            );
            assert_eq!(
                expander
                    .replace_variable(&task, Cow::Borrowed("partof$languagestring"))
                    .unwrap(),
                "partofjavascriptstring"
            );
        }

        #[test]
        fn doesnt_clobber_same_name_variables() {
            let sandbox = create_empty_sandbox();
            let project_graph = create_project_graph([]);
            let mut project = create_project(sandbox.path());
            project.language = LanguageType::JavaScript;
            let task = create_task();

            let context = create_context(sandbox.path());
            let expander = TokenExpander::new(&project_graph, &project, &context);

            assert_eq!(
                expander
                    .replace_variables(&task, "$project $projectStack $projectLayer")
                    .unwrap(),
                "project unknown unknown"
            );
            assert_eq!(
                expander
                    .replace_variables(&task, "$projectStack $project $projectLayer")
                    .unwrap(),
                "unknown project unknown"
            );
            assert_eq!(
                expander
                    .replace_variables(&task, "$projectLayer $projectStack $project")
                    .unwrap(),
                "unknown unknown project"
            );
        }

        #[test]
        fn keeps_unknown_var_as_is() {
            let sandbox = create_empty_sandbox();
            let project_graph = create_project_graph([]);
            let project = create_project(sandbox.path());
            let task = create_task();

            let context = create_context(sandbox.path());
            let expander = TokenExpander::new(&project_graph, &project, &context);

            assert_eq!(
                expander
                    .replace_variable(&task, Cow::Borrowed("$unknown"))
                    .unwrap(),
                "$unknown"
            );
        }

        // What a path like `C:\dir` looks like once bash receives it: `/c/dir`
        #[cfg(windows)]
        fn to_bash_path(path: &std::path::Path) -> String {
            let value = path.to_string_lossy().replace('\\', "/");
            let mut chars = value.chars();

            match (chars.next(), chars.next(), chars.next()) {
                (Some(drive), Some(':'), Some('/')) if drive.is_ascii_uppercase() => {
                    format!("/{}{}", drive.to_ascii_lowercase(), &value[2..])
                }
                _ => value,
            }
        }

        #[cfg(windows)]
        #[test]
        fn converts_path_vars_when_windows_shell_is_bash() {
            let sandbox = create_empty_sandbox();
            let project_graph = create_project_graph([]);
            let project = create_project(sandbox.path());
            let mut task = create_task();
            task.options.windows_shell = moon_task::TaskWindowsShell::Bash;

            let context = create_context(sandbox.path());
            let expander = TokenExpander::new(&project_graph, &project, &context);

            assert_eq!(
                expander
                    .replace_variable(&task, Cow::Borrowed("$workspaceRoot"))
                    .unwrap(),
                to_bash_path(sandbox.path())
            );
            assert_eq!(
                expander
                    .replace_variable(&task, Cow::Borrowed("$workingDir"))
                    .unwrap(),
                to_bash_path(sandbox.path())
            );
            assert_eq!(
                expander
                    .replace_variable(&task, Cow::Borrowed("$projectRoot"))
                    .unwrap(),
                to_bash_path(&project.root)
            );
        }

        #[cfg(windows)]
        #[test]
        fn keeps_native_path_vars_for_other_windows_shells() {
            let sandbox = create_empty_sandbox();
            let project_graph = create_project_graph([]);
            let project = create_project(sandbox.path());
            // Defaults to pwsh
            let task = create_task();

            let context = create_context(sandbox.path());
            let expander = TokenExpander::new(&project_graph, &project, &context);

            assert_eq!(
                expander
                    .replace_variable(&task, Cow::Borrowed("$workspaceRoot"))
                    .unwrap(),
                path::to_string(sandbox.path()).unwrap()
            );
            assert_eq!(
                expander
                    .replace_variable(&task, Cow::Borrowed("$projectRoot"))
                    .unwrap(),
                path::to_string(&project.root).unwrap()
            );
        }

        #[cfg(not(windows))]
        #[test]
        fn ignores_windows_shell_for_path_vars_on_unix() {
            let sandbox = create_empty_sandbox();
            let project_graph = create_project_graph([]);
            let project = create_project(sandbox.path());
            let mut task = create_task();
            task.options.windows_shell = moon_task::TaskWindowsShell::Bash;

            let context = create_context(sandbox.path());
            let expander = TokenExpander::new(&project_graph, &project, &context);

            assert_eq!(
                expander
                    .replace_variable(&task, Cow::Borrowed("$workspaceRoot"))
                    .unwrap(),
                path::to_string(sandbox.path()).unwrap()
            );
            assert_eq!(
                expander
                    .replace_variable(&task, Cow::Borrowed("$projectRoot"))
                    .unwrap(),
                path::to_string(&project.root).unwrap()
            );
        }
    }

    mod command {
        use super::*;

        #[test]
        #[should_panic(expected = "Token @files(sources) in task project:task cannot be used")]
        fn errors_for_func() {
            let sandbox = create_empty_sandbox();
            let project_graph = create_project_graph([]);
            let project = create_project(sandbox.path());
            let mut task = create_task();

            task.command = "@files(sources)".into();

            let context = create_context(sandbox.path());
            let mut expander = TokenExpander::new(&project_graph, &project, &context);

            expander.expand_command(&mut task).unwrap();
        }

        #[test]
        fn passes_through() {
            let sandbox = create_empty_sandbox();
            let project_graph = create_project_graph([]);
            let project = create_project(sandbox.path());
            let mut task = create_task();

            task.command = "bin".into();

            let context = create_context(sandbox.path());
            let mut expander = TokenExpander::new(&project_graph, &project, &context);

            assert_eq!(expander.expand_command(&mut task).unwrap(), "bin");
        }

        #[test]
        fn replaces_one_var() {
            let sandbox = create_empty_sandbox();
            let project_graph = create_project_graph([]);
            let project = create_project(sandbox.path());
            let mut task = create_task();

            task.command = "$project/bin".into();

            let context = create_context(sandbox.path());
            let mut expander = TokenExpander::new(&project_graph, &project, &context);

            assert_eq!(expander.expand_command(&mut task).unwrap(), "project/bin");
        }

        #[test]
        fn replaces_two_vars() {
            let sandbox = create_empty_sandbox();
            let project_graph = create_project_graph([]);
            let project = create_project(sandbox.path());
            let mut task = create_task();

            task.command = "$project/bin/$task".into();

            let context = create_context(sandbox.path());
            let mut expander = TokenExpander::new(&project_graph, &project, &context);

            assert_eq!(
                expander.expand_command(&mut task).unwrap(),
                "project/bin/task"
            );
        }

        #[test]
        fn supports_meta_func() {
            let sandbox = create_empty_sandbox();
            let project_graph = create_project_graph([]);
            let mut project = create_project(sandbox.path());

            project
                .config
                .project
                .get_or_insert(Default::default())
                .title = Some("name".into());

            let mut task = create_task();

            task.command = "@meta(name)".into();

            let context = create_context(sandbox.path());
            let mut expander = TokenExpander::new(&project_graph, &project, &context);

            assert_eq!(expander.expand_command(&mut task).unwrap(), "name");
        }

        #[test]
        fn inherits_inputs_from_env_var() {
            let sandbox = create_empty_sandbox();
            let project_graph = create_project_graph([]);
            let project = create_project(sandbox.path());
            let mut task = create_task();

            task.command = "$FOO".into();
            task.options.infer_inputs = true;

            let context = create_context(sandbox.path());
            let mut expander = TokenExpander::new(&project_graph, &project, &context);

            assert_eq!(expander.expand_command(&mut task).unwrap(), "$FOO");
            assert_eq!(task.input_env, FxHashSet::from_iter(["FOO".into()]));
        }

        #[test]
        fn doesnt_inherit_inputs_from_env_var() {
            let sandbox = create_empty_sandbox();
            let project_graph = create_project_graph([]);
            let project = create_project(sandbox.path());
            let mut task = create_task();

            task.command = "$FOO".into();
            task.options.infer_inputs = false;

            let context = create_context(sandbox.path());
            let mut expander = TokenExpander::new(&project_graph, &project, &context);

            assert_eq!(expander.expand_command(&mut task).unwrap(), "$FOO");
            assert!(task.input_env.is_empty());
        }

        #[test]
        fn doesnt_inherit_inputs_from_env_var_that_is_blacklisted() {
            let sandbox = create_empty_sandbox();
            let project_graph = create_project_graph([]);
            let project = create_project(sandbox.path());
            let mut task = create_task();

            task.command = "$CI_HEAD/$COMMIT_SHA".into();
            task.options.infer_inputs = true;

            let context = create_context(sandbox.path());
            let mut expander = TokenExpander::new(&project_graph, &project, &context);

            assert_eq!(
                expander.expand_command(&mut task).unwrap(),
                "$CI_HEAD/$COMMIT_SHA"
            );
            assert!(task.input_env.is_empty());
        }
    }

    mod args {
        use super::*;

        fn create_lib_project(root: &Path) -> Project {
            let mut project = create_project(root);
            project.source = WorkspaceRelativePathBuf::from("packages/[lib]");
            project.root = root.join("packages/[lib]");
            project
        }

        // The project's path is escaped in globs, but not in arguments
        // https://github.com/moonrepo/moon/issues/2818 (rqk8s7)
        #[test]
        fn doesnt_escape_project_source_in_paths() {
            let sandbox = create_empty_sandbox();
            let project_graph = create_project_graph([]);
            let project = create_lib_project(sandbox.path());
            let mut task = create_task();

            task.inputs = vec![
                Input::parse("src/**/*").unwrap(),
                Input::parse("!src/**/*.snap").unwrap(),
                Input::parse("file.txt").unwrap(),
            ];
            task.args = vec!["@in(0)".into(), "@in(1)".into(), "@in(2)".into()];

            let context = create_context(sandbox.path());
            let mut expander = TokenExpander::new(&project_graph, &project, &context);

            assert_eq!(
                expander.expand_args(&mut task).unwrap(),
                vec!["src/**/*", "!src/**/*.snap", "file.txt"]
            );
        }

        #[test]
        fn doesnt_escape_project_source_in_paths_from_workspace_root() {
            let sandbox = create_empty_sandbox();
            let project_graph = create_project_graph([]);
            let project = create_lib_project(sandbox.path());
            let mut task = create_task();

            task.inputs = vec![
                Input::parse("src/**/*").unwrap(),
                Input::parse("file.txt").unwrap(),
            ];
            task.args = vec!["@in(0)".into(), "@in(1)".into()];
            task.options.run_from_workspace_root = true;

            let context = create_context(sandbox.path());
            let mut expander = TokenExpander::new(&project_graph, &project, &context);

            assert_eq!(
                expander.expand_args(&mut task).unwrap(),
                vec!["packages/[lib]/src/**/*", "packages/[lib]/file.txt"]
            );
        }

        #[test]
        fn supports_meta_func() {
            let sandbox = create_empty_sandbox();
            let project_graph = create_project_graph([]);
            let mut project = create_project(sandbox.path());

            project
                .config
                .project
                .get_or_insert(Default::default())
                .title = Some("name".into());

            let mut task = create_task();

            task.args.push("@meta(name)".into());

            let context = create_context(sandbox.path());
            let mut expander = TokenExpander::new(&project_graph, &project, &context);

            assert_eq!(expander.expand_args(&mut task).unwrap(), vec!["name"]);
        }

        #[test]
        fn inherits_inputs_from_env_var() {
            let sandbox = create_empty_sandbox();
            let project_graph = create_project_graph([]);
            let project = create_project(sandbox.path());
            let mut task = create_task();

            task.args.push("$FOO".into());
            task.options.infer_inputs = true;

            let context = create_context(sandbox.path());
            let mut expander = TokenExpander::new(&project_graph, &project, &context);

            assert_eq!(expander.expand_args(&mut task).unwrap(), vec!["$FOO"]);
            assert_eq!(task.input_env, FxHashSet::from_iter(["FOO".into()]));
        }

        #[test]
        fn doesnt_inherit_inputs_from_env_var() {
            let sandbox = create_empty_sandbox();
            let project_graph = create_project_graph([]);
            let project = create_project(sandbox.path());
            let mut task = create_task();

            task.args.push("$FOO".into());
            task.options.infer_inputs = false;

            let context = create_context(sandbox.path());
            let mut expander = TokenExpander::new(&project_graph, &project, &context);

            assert_eq!(expander.expand_args(&mut task).unwrap(), vec!["$FOO"]);
            assert!(task.input_env.is_empty());
        }

        #[test]
        fn inherits_inputs_from_token_func() {
            let sandbox = create_sandbox("file-group");
            let project_graph = create_project_graph([]);
            let project = create_project(sandbox.path());
            let mut task = create_task();

            task.args.push("@group(all)".into());
            task.options.infer_inputs = true;

            let context = create_context(sandbox.path());
            let mut expander = TokenExpander::new(&project_graph, &project, &context);

            assert_eq!(
                expander.expand_args(&mut task).unwrap(),
                vec![
                    "config.yml",
                    "dir/subdir",
                    "*.md",
                    "**/*.json",
                    "!node_modules/**/*"
                ]
            );
            assert_eq!(
                task.input_files,
                FxHashMap::from_iter([
                    ("project/source/config.yml".into(), TaskFileInput::default()),
                    ("project/source/dir/subdir".into(), TaskFileInput::default()),
                ])
            );
            assert_eq!(
                task.input_globs,
                FxHashMap::from_iter([
                    ("project/source/**/*.json".into(), TaskGlobInput::default()),
                    ("project/source/*.md".into(), TaskGlobInput::default()),
                    (
                        "!project/source/node_modules/**/*".into(),
                        TaskGlobInput::default()
                    ),
                ])
            );
        }

        #[test]
        fn doesnt_inherit_inputs_from_token_func() {
            let sandbox = create_sandbox("file-group");
            let project_graph = create_project_graph([]);
            let project = create_project(sandbox.path());
            let mut task = create_task();

            task.args.push("@group(all)".into());
            task.options.infer_inputs = false;

            let context = create_context(sandbox.path());
            let mut expander = TokenExpander::new(&project_graph, &project, &context);

            assert_eq!(
                expander.expand_args(&mut task).unwrap(),
                vec![
                    "config.yml",
                    "dir/subdir",
                    "*.md",
                    "**/*.json",
                    "!node_modules/**/*"
                ]
            );
            assert!(task.input_files.is_empty());
            assert!(task.input_globs.is_empty());
        }

        #[test]
        fn can_use_env_and_token_vars_together() {
            let sandbox = create_empty_sandbox();
            let project_graph = create_project_graph([]);
            let project = create_project(sandbox.path());
            let mut task = create_task();

            task.env.insert("FOO".into(), Some("bar".into()));
            task.args.push("$FOO/$project".into());

            let context = create_context(sandbox.path());
            let mut expander = TokenExpander::new(&project_graph, &project, &context);

            assert_eq!(
                expander.expand_args(&mut task).unwrap(),
                vec!["$FOO/project"]
            );
        }
    }

    mod envs {
        use super::*;

        #[test]
        fn passes_through() {
            let sandbox = create_empty_sandbox();
            let project_graph = create_project_graph([]);
            let project = create_project(sandbox.path());
            let mut task = create_task();

            task.env.insert("KEY".into(), Some("value".into()));

            let context = create_context(sandbox.path());
            let mut expander = TokenExpander::new(&project_graph, &project, &context);

            assert_eq!(
                expander.expand_env(&mut task).unwrap(),
                EnvMap::from_iter([("KEY".into(), Some("value".into()))])
            );
        }

        #[test]
        fn replaces_one_var() {
            let sandbox = create_empty_sandbox();
            let project_graph = create_project_graph([]);
            let project = create_project(sandbox.path());
            let mut task = create_task();

            task.env.insert("VAR".into(), Some("$project-prod".into()));

            let context = create_context(sandbox.path());
            let mut expander = TokenExpander::new(&project_graph, &project, &context);

            assert_eq!(
                expander.expand_env(&mut task).unwrap(),
                EnvMap::from_iter([("VAR".into(), Some("project-prod".into()))])
            );
        }

        #[test]
        fn replaces_two_vars() {
            let sandbox = create_empty_sandbox();
            let project_graph = create_project_graph([]);
            let project = create_project(sandbox.path());
            let mut task = create_task();

            task.env
                .insert("VARS".into(), Some("$project-debug-$task".into()));

            let context = create_context(sandbox.path());
            let mut expander = TokenExpander::new(&project_graph, &project, &context);

            assert_eq!(
                expander.expand_env(&mut task).unwrap(),
                EnvMap::from_iter([("VARS".into(), Some("project-debug-task".into()))])
            );
        }

        #[test]
        fn inherits_inputs_from_token_func() {
            let sandbox = create_sandbox("file-group");
            let project_graph = create_project_graph([]);
            let project = create_project(sandbox.path());
            let mut task = create_task();

            task.env.insert("GROUP".into(), Some("@group(all)".into()));
            task.options.infer_inputs = true;

            let context = create_context(sandbox.path());
            let mut expander = TokenExpander::new(&project_graph, &project, &context);

            assert_eq!(
                expander.expand_env(&mut task).unwrap(),
                EnvMap::from_iter([(
                    "GROUP".into(),
                    Some("config.yml,dir/subdir,*.md,**/*.json,!node_modules/**/*".into())
                )])
            );
            assert_eq!(
                task.input_files,
                FxHashMap::from_iter([
                    ("project/source/config.yml".into(), TaskFileInput::default()),
                    ("project/source/dir/subdir".into(), TaskFileInput::default()),
                ])
            );
            assert_eq!(
                task.input_globs,
                FxHashMap::from_iter([
                    ("project/source/**/*.json".into(), TaskGlobInput::default()),
                    ("project/source/*.md".into(), TaskGlobInput::default()),
                    (
                        "!project/source/node_modules/**/*".into(),
                        TaskGlobInput::default()
                    ),
                ])
            );
        }

        #[test]
        fn doesnt_inherit_inputs_from_token_func() {
            let sandbox = create_sandbox("file-group");
            let project_graph = create_project_graph([]);
            let project = create_project(sandbox.path());
            let mut task = create_task();

            task.env.insert("GROUP".into(), Some("@group(all)".into()));
            task.options.infer_inputs = false;

            let context = create_context(sandbox.path());
            let mut expander = TokenExpander::new(&project_graph, &project, &context);

            assert_eq!(
                expander.expand_env(&mut task).unwrap(),
                EnvMap::from_iter([(
                    "GROUP".into(),
                    Some("config.yml,dir/subdir,*.md,**/*.json,!node_modules/**/*".into())
                )])
            );
            assert!(task.input_files.is_empty());
            assert!(task.input_globs.is_empty());
        }

        #[test]
        fn supports_group_func() {
            let sandbox = create_sandbox("file-group");
            let project_graph = create_project_graph([]);
            let project = create_project(sandbox.path());
            let mut task = create_task();

            task.env.insert("GROUP".into(), Some("@group(all)".into()));

            let context = create_context(sandbox.path());
            let mut expander = TokenExpander::new(&project_graph, &project, &context);

            assert_eq!(
                expander.expand_env(&mut task).unwrap(),
                EnvMap::from_iter([(
                    "GROUP".into(),
                    Some("config.yml,dir/subdir,*.md,**/*.json,!node_modules/**/*".into())
                )])
            );
        }

        #[test]
        fn supports_dirs_func() {
            let sandbox = create_sandbox("file-group");
            let project_graph = create_project_graph([]);
            let project = create_project(sandbox.path());
            let mut task = create_task();

            task.env.insert("DIRS".into(), Some("@dirs(dirs)".into()));

            let context = create_context(sandbox.path());
            let mut expander = TokenExpander::new(&project_graph, &project, &context);

            assert_eq!(
                expander.expand_env(&mut task).unwrap(),
                EnvMap::from_iter([("DIRS".into(), Some("dir/subdir,other".into()))])
            );
        }

        #[test]
        fn supports_files_func() {
            let sandbox = create_sandbox("file-group");
            let project_graph = create_project_graph([]);
            let project = create_project(sandbox.path());
            let mut task = create_task();

            task.env.insert("FILES".into(), Some("@files(all)".into()));

            let context = create_context(sandbox.path());
            let mut expander = TokenExpander::new(&project_graph, &project, &context);

            assert_eq!(
                expander.expand_env(&mut task).unwrap(),
                EnvMap::from_iter([(
                    "FILES".into(),
                    Some("config.yml,dir/subdir/nested.json,docs.md,other/file.json".into())
                )])
            );
        }

        #[test]
        fn supports_globs_func() {
            let sandbox = create_sandbox("file-group");
            let project_graph = create_project_graph([]);
            let project = create_project(sandbox.path());
            let mut task = create_task();

            task.env.insert("GLOBS".into(), Some("@globs(all)".into()));

            let context = create_context(sandbox.path());
            let mut expander = TokenExpander::new(&project_graph, &project, &context);

            assert_eq!(
                expander.expand_env(&mut task).unwrap(),
                EnvMap::from_iter([(
                    "GLOBS".into(),
                    Some("*.md,**/*.json,!node_modules/**/*".into())
                )])
            );
        }

        #[test]
        fn supports_root_func() {
            let sandbox = create_sandbox("file-group");
            let project_graph = create_project_graph([]);
            let project = create_project(sandbox.path());
            let mut task = create_task();

            task.env.insert("ROOT".into(), Some("@root(all)".into()));

            let context = create_context(sandbox.path());
            let mut expander = TokenExpander::new(&project_graph, &project, &context);

            assert_eq!(
                expander.expand_env(&mut task).unwrap(),
                EnvMap::from_iter([("ROOT".into(), Some("dir/subdir".into()))])
            );
        }

        #[test]
        fn supports_meta_func() {
            let sandbox = create_empty_sandbox();
            let project_graph = create_project_graph([]);
            let mut project = create_project(sandbox.path());

            project
                .config
                .project
                .get_or_insert(Default::default())
                .title = Some("name".into());

            let mut task = create_task();

            task.env.insert("ROOT".into(), Some("@meta(name)".into()));

            let context = create_context(sandbox.path());
            let mut expander = TokenExpander::new(&project_graph, &project, &context);

            assert_eq!(
                expander.expand_env(&mut task).unwrap(),
                EnvMap::from_iter([("ROOT".into(), Some("name".into()))])
            );
        }

        #[test]
        #[should_panic(
            expected = "Token @in(0) in task project:task cannot be used within task env."
        )]
        fn errors_for_in_func() {
            let sandbox = create_sandbox("file-group");
            let project_graph = create_project_graph([]);
            let project = create_project(sandbox.path());
            let mut task = create_task();

            task.env.insert("IN".into(), Some("@in(0)".into()));

            let context = create_context(sandbox.path());
            let mut expander = TokenExpander::new(&project_graph, &project, &context);

            expander.expand_env(&mut task).unwrap();
        }

        #[test]
        #[should_panic(
            expected = "Token @out(0) in task project:task cannot be used within task env."
        )]
        fn errors_for_out_func() {
            let sandbox = create_sandbox("file-group");
            let project_graph = create_project_graph([]);
            let project = create_project(sandbox.path());
            let mut task = create_task();

            task.env.insert("OUT".into(), Some("@out(0)".into()));

            let context = create_context(sandbox.path());
            let mut expander = TokenExpander::new(&project_graph, &project, &context);

            expander.expand_env(&mut task).unwrap();
        }

        #[test]
        #[should_panic(
            expected = "Token @envs(envs) in task project:task cannot be used within task env."
        )]
        fn errors_for_envs_func() {
            let sandbox = create_sandbox("file-group");
            let project_graph = create_project_graph([]);
            let project = create_project(sandbox.path());
            let mut task = create_task();

            task.env.insert("OUT".into(), Some("@envs(envs)".into()));

            let context = create_context(sandbox.path());
            let mut expander = TokenExpander::new(&project_graph, &project, &context);

            expander.expand_env(&mut task).unwrap();
        }
    }

    mod inputs {
        use super::*;

        #[test]
        fn supports_env_var() {
            let sandbox = create_empty_sandbox();
            let project_graph = create_project_graph([]);
            let project = create_project(sandbox.path());
            let mut task = create_task();

            task.inputs = vec![Input::EnvVar("FOO_BAR".into())];

            let context = create_context(sandbox.path());
            let mut expander = TokenExpander::new(&project_graph, &project, &context);

            assert_eq!(
                expander.expand_inputs(&task).unwrap(),
                ExpandedResult {
                    env: vec!["FOO_BAR".into()],
                    ..ExpandedResult::default()
                }
            );
        }

        #[test]
        fn supports_env_var_glob() {
            let sandbox = create_empty_sandbox();
            let project_graph = create_project_graph([]);
            let project = create_project(sandbox.path());
            let mut task = create_task();

            task.inputs = vec![Input::EnvVarGlob("FOO_*".into())];

            let bag = GlobalEnvBag::instance();
            bag.set("FOO_ONE", "1");
            bag.set("FOO_TWO", "2");
            bag.set("FOO_THREE", "3");
            bag.set("BAR_ONE", "1");

            let context = create_context(sandbox.path());
            let mut expander = TokenExpander::new(&project_graph, &project, &context);

            let mut result = expander.expand_inputs(&task).unwrap();
            result.env.sort();

            assert_eq!(
                result,
                ExpandedResult {
                    env: vec!["FOO_ONE".into(), "FOO_THREE".into(), "FOO_TWO".into()],
                    ..ExpandedResult::default()
                }
            );

            bag.remove("FOO_ONE");
            bag.remove("FOO_TWO");
            bag.remove("FOO_THREE");
            bag.remove("BAR_ONE");
        }

        #[test]
        fn supports_group_func() {
            let sandbox = create_sandbox("file-group");
            let project_graph = create_project_graph([]);
            let project = create_project(sandbox.path());
            let mut task = create_task();

            task.inputs = vec![Input::TokenFunc("@group(all)".into())];

            let context = create_context(sandbox.path());
            let mut expander = TokenExpander::new(&project_graph, &project, &context);

            assert_eq!(
                expander.expand_inputs(&task).unwrap(),
                ExpandedResult {
                    files: vec![
                        WorkspaceRelativePathBuf::from("project/source/config.yml"),
                        WorkspaceRelativePathBuf::from("project/source/dir/subdir")
                    ],
                    globs: vec![
                        WorkspaceRelativeGlob::from("project/source/*.md"),
                        WorkspaceRelativeGlob::from("project/source/**/*.json"),
                        WorkspaceRelativeGlob::from("!project/source/node_modules/**/*"),
                    ],
                    ..ExpandedResult::default()
                }
            );
        }

        #[test]
        fn supports_group_via_input() {
            let sandbox = create_sandbox("file-group");
            let project_graph = create_project_graph([]);
            let project = create_project(sandbox.path());
            let mut task = create_task();

            task.inputs = vec![Input::FileGroup(FileGroupInput {
                group: Id::raw("all"),
                format: FileGroupInputFormat::Static,
                affected_only: false,
            })];

            let context = create_context(sandbox.path());
            let mut expander = TokenExpander::new(&project_graph, &project, &context);

            assert_eq!(
                expander.expand_inputs(&task).unwrap(),
                ExpandedResult {
                    files: vec![
                        WorkspaceRelativePathBuf::from("project/source/config.yml"),
                        WorkspaceRelativePathBuf::from("project/source/dir/subdir")
                    ],
                    globs: vec![
                        WorkspaceRelativeGlob::from("project/source/*.md"),
                        WorkspaceRelativeGlob::from("project/source/**/*.json"),
                        WorkspaceRelativeGlob::from("!project/source/node_modules/**/*"),
                    ],
                    ..ExpandedResult::default()
                }
            );
        }

        #[test]
        fn supports_dirs_func() {
            let sandbox = create_sandbox("file-group");
            let project_graph = create_project_graph([]);
            let project = create_project(sandbox.path());
            let mut task = create_task();

            task.inputs = vec![Input::TokenFunc("@dirs(dirs)".into())];

            let context = create_context(sandbox.path());
            let mut expander = TokenExpander::new(&project_graph, &project, &context);

            assert_eq!(
                expander.expand_inputs(&task).unwrap(),
                ExpandedResult {
                    files: vec![
                        WorkspaceRelativePathBuf::from("project/source/dir/subdir"),
                        WorkspaceRelativePathBuf::from("project/source/other"),
                    ],
                    globs: vec![],
                    ..ExpandedResult::default()
                }
            );
        }

        #[test]
        fn supports_dirs_via_input() {
            let sandbox = create_sandbox("file-group");
            let project_graph = create_project_graph([]);
            let project = create_project(sandbox.path());
            let mut task = create_task();

            task.inputs = vec![Input::FileGroup(FileGroupInput {
                group: Id::raw("dirs"),
                format: FileGroupInputFormat::Dirs,
                affected_only: false,
            })];

            let context = create_context(sandbox.path());
            let mut expander = TokenExpander::new(&project_graph, &project, &context);

            assert_eq!(
                expander.expand_inputs(&task).unwrap(),
                ExpandedResult {
                    files: vec![
                        WorkspaceRelativePathBuf::from("project/source/dir/subdir"),
                        WorkspaceRelativePathBuf::from("project/source/other"),
                    ],
                    globs: vec![],
                    ..ExpandedResult::default()
                }
            );
        }

        #[test]
        fn supports_files_func() {
            let sandbox = create_sandbox("file-group");
            let project_graph = create_project_graph([]);
            let project = create_project(sandbox.path());
            let mut task = create_task();

            task.inputs = vec![Input::TokenFunc("@files(all)".into())];

            let context = create_context(sandbox.path());
            let mut expander = TokenExpander::new(&project_graph, &project, &context);

            assert_eq!(
                expander.expand_inputs(&task).unwrap(),
                ExpandedResult {
                    files: vec![
                        WorkspaceRelativePathBuf::from("project/source/config.yml"),
                        WorkspaceRelativePathBuf::from("project/source/dir/subdir/nested.json"),
                        WorkspaceRelativePathBuf::from("project/source/docs.md"),
                        WorkspaceRelativePathBuf::from("project/source/other/file.json"),
                    ],
                    globs: vec![],
                    ..ExpandedResult::default()
                }
            );
        }

        #[test]
        fn supports_files_via_input() {
            let sandbox = create_sandbox("file-group");
            let project_graph = create_project_graph([]);
            let project = create_project(sandbox.path());
            let mut task = create_task();

            task.inputs = vec![Input::FileGroup(FileGroupInput {
                group: Id::raw("all"),
                format: FileGroupInputFormat::Files,
                affected_only: false,
            })];

            let context = create_context(sandbox.path());
            let mut expander = TokenExpander::new(&project_graph, &project, &context);

            assert_eq!(
                expander.expand_inputs(&task).unwrap(),
                ExpandedResult {
                    files: vec![
                        WorkspaceRelativePathBuf::from("project/source/config.yml"),
                        WorkspaceRelativePathBuf::from("project/source/dir/subdir/nested.json"),
                        WorkspaceRelativePathBuf::from("project/source/docs.md"),
                        WorkspaceRelativePathBuf::from("project/source/other/file.json"),
                    ],
                    globs: vec![],
                    ..ExpandedResult::default()
                }
            );
        }

        #[test]
        fn supports_globs_func() {
            let sandbox = create_sandbox("file-group");
            let project_graph = create_project_graph([]);
            let project = create_project(sandbox.path());
            let mut task = create_task();

            task.inputs = vec![Input::TokenFunc("@globs(all)".into())];

            let context = create_context(sandbox.path());
            let mut expander = TokenExpander::new(&project_graph, &project, &context);

            assert_eq!(
                expander.expand_inputs(&task).unwrap(),
                ExpandedResult {
                    files: vec![],
                    globs: vec![
                        WorkspaceRelativeGlob::from("project/source/*.md"),
                        WorkspaceRelativeGlob::from("project/source/**/*.json"),
                        WorkspaceRelativeGlob::from("!project/source/node_modules/**/*"),
                    ],
                    ..ExpandedResult::default()
                }
            );
        }

        #[test]
        fn supports_globs_via_input() {
            let sandbox = create_sandbox("file-group");
            let project_graph = create_project_graph([]);
            let project = create_project(sandbox.path());
            let mut task = create_task();

            task.inputs = vec![Input::FileGroup(FileGroupInput {
                group: Id::raw("all"),
                format: FileGroupInputFormat::Globs,
                affected_only: false,
            })];

            let context = create_context(sandbox.path());
            let mut expander = TokenExpander::new(&project_graph, &project, &context);

            assert_eq!(
                expander.expand_inputs(&task).unwrap(),
                ExpandedResult {
                    files: vec![],
                    globs: vec![
                        WorkspaceRelativeGlob::from("project/source/*.md"),
                        WorkspaceRelativeGlob::from("project/source/**/*.json"),
                        WorkspaceRelativeGlob::from("!project/source/node_modules/**/*"),
                    ],
                    ..ExpandedResult::default()
                }
            );
        }

        #[test]
        fn supports_root_func() {
            let sandbox = create_sandbox("file-group");
            let project_graph = create_project_graph([]);
            let project = create_project(sandbox.path());
            let mut task = create_task();

            task.inputs = vec![Input::TokenFunc("@root(all)".into())];

            let context = create_context(sandbox.path());
            let mut expander = TokenExpander::new(&project_graph, &project, &context);

            assert_eq!(
                expander.expand_inputs(&task).unwrap(),
                ExpandedResult {
                    files: vec![WorkspaceRelativePathBuf::from("project/source/dir/subdir")],
                    globs: vec![],
                    ..ExpandedResult::default()
                }
            );
        }

        #[test]
        fn supports_root_via_input() {
            let sandbox = create_sandbox("file-group");
            let project_graph = create_project_graph([]);
            let project = create_project(sandbox.path());
            let mut task = create_task();

            task.inputs = vec![Input::FileGroup(FileGroupInput {
                group: Id::raw("all"),
                format: FileGroupInputFormat::Root,
                affected_only: false,
            })];

            let context = create_context(sandbox.path());
            let mut expander = TokenExpander::new(&project_graph, &project, &context);

            assert_eq!(
                expander.expand_inputs(&task).unwrap(),
                ExpandedResult {
                    files: vec![WorkspaceRelativePathBuf::from("project/source/dir/subdir")],
                    globs: vec![],
                    ..ExpandedResult::default()
                }
            );
        }

        #[test]
        fn supports_envs_func() {
            let sandbox = create_sandbox("file-group");
            let project_graph = create_project_graph([]);
            let project = create_project(sandbox.path());
            let mut task = create_task();

            task.inputs = vec![Input::TokenFunc("@envs(envs)".into())];

            let context = create_context(sandbox.path());
            let mut expander = TokenExpander::new(&project_graph, &project, &context);

            assert_eq!(
                expander.expand_inputs(&task).unwrap(),
                ExpandedResult {
                    env: vec!["FOO_BAR".into()],
                    ..ExpandedResult::default()
                }
            );
        }

        // https://github.com/moonrepo/moon/issues/2818
        #[test]
        fn expands_env_var_globs_in_file_group_envs_and_group_funcs() {
            let sandbox = create_sandbox("file-group");
            let project_graph = create_project_graph([]);
            let mut project = create_project(sandbox.path());

            let mut group = FileGroup::new("env_globs").unwrap();
            group
                .add(&Input::EnvVar("FG_GLOB_EXACT".into()), "")
                .unwrap();
            group
                .add(&Input::EnvVarGlob("FG_GLOB_TEST_*".into()), "")
                .unwrap();
            project.file_groups.insert(Id::raw("env_globs"), group);

            let bag = GlobalEnvBag::instance();
            bag.set("FG_GLOB_TEST_ONE", "1");
            bag.set("FG_GLOB_TEST_TWO", "2");
            bag.set("FG_GLOB_OTHER", "3");

            let context = create_context(sandbox.path());
            let mut expander = TokenExpander::new(&project_graph, &project, &context);

            let mut envs_task = create_task();
            envs_task.inputs = vec![Input::TokenFunc("@envs(env_globs)".into())];
            let mut envs_result = expander.expand_inputs(&envs_task).unwrap();
            envs_result.env.sort();

            let mut group_task = create_task();
            group_task.inputs = vec![Input::TokenFunc("@group(env_globs)".into())];
            let mut group_result = expander.expand_inputs(&group_task).unwrap();
            group_result.env.sort();

            let mut input_task = create_task();
            input_task.inputs = vec![Input::FileGroup(FileGroupInput {
                group: Id::raw("env_globs"),
                format: FileGroupInputFormat::Envs,
                affected_only: false,
            })];
            let mut input_result = expander.expand_inputs(&input_task).unwrap();
            input_result.env.sort();

            bag.remove("FG_GLOB_TEST_ONE");
            bag.remove("FG_GLOB_TEST_TWO");
            bag.remove("FG_GLOB_OTHER");

            let expected = ExpandedResult {
                env: vec![
                    "FG_GLOB_EXACT".into(),
                    "FG_GLOB_TEST_ONE".into(),
                    "FG_GLOB_TEST_TWO".into(),
                ],
                ..ExpandedResult::default()
            };

            assert_eq!(envs_result, expected);
            assert_eq!(group_result, expected);
            assert_eq!(input_result, expected);
        }

        #[test]
        #[should_panic(
            expected = "Token @in(0) in task project:task cannot be used within task inputs."
        )]
        fn errors_for_in_func() {
            let sandbox = create_sandbox("file-group");
            let project_graph = create_project_graph([]);
            let project = create_project(sandbox.path());
            let mut task = create_task();

            task.inputs = vec![Input::TokenFunc("@in(0)".into())];

            let context = create_context(sandbox.path());
            let mut expander = TokenExpander::new(&project_graph, &project, &context);

            expander.expand_inputs(&task).unwrap();
        }

        #[test]
        #[should_panic(
            expected = "Token @out(0) in task project:task cannot be used within task inputs."
        )]
        fn errors_for_out_func() {
            let sandbox = create_sandbox("file-group");
            let project_graph = create_project_graph([]);
            let project = create_project(sandbox.path());
            let mut task = create_task();

            task.inputs = vec![Input::TokenFunc("@out(0)".into())];

            let context = create_context(sandbox.path());
            let mut expander = TokenExpander::new(&project_graph, &project, &context);

            expander.expand_inputs(&task).unwrap();
        }

        #[test]
        #[should_panic(
            expected = "Token @meta(name) in task project:task cannot be used within task inputs."
        )]
        fn errors_for_meta_func() {
            let sandbox = create_sandbox("file-group");
            let project_graph = create_project_graph([]);
            let project = create_project(sandbox.path());
            let mut task = create_task();

            task.inputs = vec![Input::TokenFunc("@meta(name)".into())];

            let context = create_context(sandbox.path());
            let mut expander = TokenExpander::new(&project_graph, &project, &context);

            expander.expand_inputs(&task).unwrap();
        }

        #[test]
        fn supports_vars() {
            let sandbox = create_empty_sandbox();
            let project_graph = create_project_graph([]);
            let project = create_project(sandbox.path());
            let mut task = create_task();

            task.inputs = vec![
                Input::TokenVar("$target".into()),
                Input::TokenVar("$taskToolchain".into()),
            ];

            let context = create_context(sandbox.path());
            let mut expander = TokenExpander::new(&project_graph, &project, &context);

            assert_eq!(
                expander.expand_inputs(&task).unwrap(),
                ExpandedResult {
                    files: vec![
                        WorkspaceRelativePathBuf::from("project/source/project:task"),
                        WorkspaceRelativePathBuf::from("project/source/system"),
                    ],
                    globs: vec![],
                    ..ExpandedResult::default()
                }
            );
        }

        #[test]
        fn supports_vars_in_paths() {
            let sandbox = create_empty_sandbox();
            let project_graph = create_project_graph([]);
            let project = create_project(sandbox.path());
            let mut task = create_task();

            task.inputs = vec![
                Input::parse("$task/file.txt").unwrap(),
                Input::parse("$task/files/**/*").unwrap(),
                Input::parse("/cache/$target/file.txt").unwrap(),
                Input::parse("/cache/$target/files/**/*").unwrap(),
            ];

            let context = create_context(sandbox.path());
            let mut expander = TokenExpander::new(&project_graph, &project, &context);

            assert_eq!(
                expander.expand_inputs(&task).unwrap(),
                ExpandedResult {
                    files_for_input: create_file_input_map(vec![
                        "project/source/task/file.txt",
                        "cache/project:task/file.txt",
                    ]),
                    globs_for_input: create_glob_input_map(vec![
                        "project/source/task/files/**/*",
                        "cache/project:task/files/**/*",
                    ]),
                    ..ExpandedResult::default()
                }
            );
        }

        // https://github.com/moonrepo/moon/issues/2818 (rqk8s7)
        #[test]
        fn doesnt_substitute_vars_in_project_source() {
            let sandbox = create_empty_sandbox();
            let mut other = create_project(sandbox.path());
            other.id = Id::raw("other");
            other.source = WorkspaceRelativePathBuf::from("packages/$X");
            other.root = sandbox.path().join("packages/$X");
            let project_graph = create_project_graph([other]);

            let mut project = create_project(sandbox.path());
            project.source = WorkspaceRelativePathBuf::from("packages/$X");
            project.root = sandbox.path().join("packages/$X");

            let mut task = create_task();
            task.env.insert("X".into(), Some("replaced".into()));
            task.env.insert("FOO".into(), Some("bar".into()));
            task.inputs = vec![
                Input::parse("src/$FOO.txt").unwrap(),
                Input::parse("src/$FOO/**/*").unwrap(),
                Input::parse("!src/$FOO/*.test.js").unwrap(),
                Input::parse("project://other").unwrap(),
                Input::parse("project://other?filter=lib/$FOO/**/*").unwrap(),
            ];
            task.outputs = vec![
                Output::File(stub_file_output("dist/$FOO.js")),
                Output::Glob(stub_glob_output("dist/$FOO/**/*")),
            ];

            let context = create_context(sandbox.path());
            let mut expander = TokenExpander::new(&project_graph, &project, &context);

            let inputs = expander.expand_inputs(&task).unwrap();
            assert_eq!(
                inputs.files_for_input,
                create_file_input_map(vec!["packages/$X/src/bar.txt"])
            );
            assert_eq!(
                inputs.globs_for_input,
                FxHashMap::from_iter([
                    (
                        WorkspaceRelativePathBuf::from("packages/$X/src/bar/**/*"),
                        TaskGlobInput {
                            escaped: Some(WorkspaceRelativePathBuf::from(
                                "packages/\\$X/src/bar/**/*"
                            )),
                            ..TaskGlobInput::default()
                        },
                    ),
                    (
                        WorkspaceRelativePathBuf::from("!packages/$X/src/bar/*.test.js"),
                        TaskGlobInput {
                            escaped: Some(WorkspaceRelativePathBuf::from(
                                "!packages/\\$X/src/bar/*.test.js"
                            )),
                            ..TaskGlobInput::default()
                        },
                    ),
                    (
                        WorkspaceRelativePathBuf::from("packages/$X/**/*"),
                        TaskGlobInput {
                            escaped: Some(WorkspaceRelativePathBuf::from("packages/\\$X/**/*")),
                            ..TaskGlobInput::default()
                        },
                    ),
                    (
                        WorkspaceRelativePathBuf::from("packages/$X/lib/bar/**/*"),
                        TaskGlobInput {
                            escaped: Some(WorkspaceRelativePathBuf::from(
                                "packages/\\$X/lib/bar/**/*"
                            )),
                            ..TaskGlobInput::default()
                        },
                    ),
                ])
            );

            let outputs = expander.expand_outputs(&task).unwrap();
            assert_eq!(
                outputs.files_for_output,
                create_file_output_map(vec!["packages/$X/dist/bar.js"])
            );
            assert_eq!(
                outputs.globs_for_output,
                FxHashMap::from_iter([(
                    WorkspaceRelativePathBuf::from("packages/$X/dist/bar/**/*"),
                    moon_task::TaskGlobOutput {
                        escaped: Some(WorkspaceRelativePathBuf::from(
                            "packages/\\$X/dist/bar/**/*",
                        )),
                    },
                )])
            );

            // Also verify `@in` and `@out` tokens don't substitute inside project source
            expander.scope = moon_task_expander::TokenScope::Args;
            let in_res = expander.replace_function(&task, "@in(0)").unwrap();
            assert_eq!(
                in_res.files,
                vec![WorkspaceRelativePathBuf::from("packages/$X/src/bar.txt")]
            );
            let out_res = expander.replace_function(&task, "@out(1)").unwrap();
            assert_eq!(
                out_res.globs,
                vec![WorkspaceRelativeGlob {
                    path: WorkspaceRelativePathBuf::from("packages/$X/dist/bar/**/*"),
                    escaped: Some(WorkspaceRelativePathBuf::from(
                        "packages/\\$X/dist/bar/**/*"
                    )),
                }]
            );
        }
    }

    mod outputs {
        use super::*;

        #[test]
        fn supports_group_func() {
            let sandbox = create_sandbox("file-group");
            let project_graph = create_project_graph([]);
            let project = create_project(sandbox.path());
            let mut task = create_task();

            task.outputs = vec![Output::TokenFunc("@group(all)".into())];

            let context = create_context(sandbox.path());
            let mut expander = TokenExpander::new(&project_graph, &project, &context);

            assert_eq!(
                expander.expand_outputs(&task).unwrap(),
                ExpandedResult {
                    files: vec![
                        WorkspaceRelativePathBuf::from("project/source/config.yml"),
                        WorkspaceRelativePathBuf::from("project/source/dir/subdir")
                    ],
                    globs: vec![
                        WorkspaceRelativeGlob::from("project/source/*.md"),
                        WorkspaceRelativeGlob::from("project/source/**/*.json"),
                        WorkspaceRelativeGlob::from("!project/source/node_modules/**/*"),
                    ],
                    ..ExpandedResult::default()
                }
            );
        }

        #[test]
        fn supports_dirs_func() {
            let sandbox = create_sandbox("file-group");
            let project_graph = create_project_graph([]);
            let project = create_project(sandbox.path());
            let mut task = create_task();

            task.outputs = vec![Output::TokenFunc("@dirs(dirs)".into())];

            let context = create_context(sandbox.path());
            let mut expander = TokenExpander::new(&project_graph, &project, &context);

            assert_eq!(
                expander.expand_outputs(&task).unwrap(),
                ExpandedResult {
                    files: vec![
                        WorkspaceRelativePathBuf::from("project/source/dir/subdir"),
                        WorkspaceRelativePathBuf::from("project/source/other"),
                    ],
                    globs: vec![],
                    ..ExpandedResult::default()
                }
            );
        }

        #[test]
        fn supports_files_func() {
            let sandbox = create_sandbox("file-group");
            let project_graph = create_project_graph([]);
            let project = create_project(sandbox.path());
            let mut task = create_task();

            task.outputs = vec![Output::TokenFunc("@files(all)".into())];

            let context = create_context(sandbox.path());
            let mut expander = TokenExpander::new(&project_graph, &project, &context);

            assert_eq!(
                expander.expand_outputs(&task).unwrap(),
                ExpandedResult {
                    files: vec![
                        WorkspaceRelativePathBuf::from("project/source/config.yml"),
                        WorkspaceRelativePathBuf::from("project/source/dir/subdir/nested.json"),
                        WorkspaceRelativePathBuf::from("project/source/docs.md"),
                        WorkspaceRelativePathBuf::from("project/source/other/file.json"),
                    ],
                    globs: vec![],
                    ..ExpandedResult::default()
                }
            );
        }

        #[test]
        fn supports_globs_func() {
            let sandbox = create_sandbox("file-group");
            let project_graph = create_project_graph([]);
            let project = create_project(sandbox.path());
            let mut task = create_task();

            task.outputs = vec![Output::TokenFunc("@globs(all)".into())];

            let context = create_context(sandbox.path());
            let mut expander = TokenExpander::new(&project_graph, &project, &context);

            assert_eq!(
                expander.expand_outputs(&task).unwrap(),
                ExpandedResult {
                    files: vec![],
                    globs: vec![
                        WorkspaceRelativeGlob::from("project/source/*.md"),
                        WorkspaceRelativeGlob::from("project/source/**/*.json"),
                        WorkspaceRelativeGlob::from("!project/source/node_modules/**/*"),
                    ],
                    ..ExpandedResult::default()
                }
            );
        }

        #[test]
        fn supports_root_func() {
            let sandbox = create_sandbox("file-group");
            let project_graph = create_project_graph([]);
            let project = create_project(sandbox.path());
            let mut task = create_task();

            task.outputs = vec![Output::TokenFunc("@root(all)".into())];

            let context = create_context(sandbox.path());
            let mut expander = TokenExpander::new(&project_graph, &project, &context);

            assert_eq!(
                expander.expand_outputs(&task).unwrap(),
                ExpandedResult {
                    files: vec![WorkspaceRelativePathBuf::from("project/source/dir/subdir")],
                    globs: vec![],
                    ..ExpandedResult::default()
                }
            );
        }

        #[test]
        #[should_panic(
            expected = "Token @in(0) in task project:task cannot be used within task outputs."
        )]
        fn errors_for_in_func() {
            let sandbox = create_sandbox("file-group");
            let project_graph = create_project_graph([]);
            let project = create_project(sandbox.path());
            let mut task = create_task();

            task.outputs = vec![Output::TokenFunc("@in(0)".into())];

            let context = create_context(sandbox.path());
            let mut expander = TokenExpander::new(&project_graph, &project, &context);

            expander.expand_outputs(&task).unwrap();
        }

        #[test]
        #[should_panic(
            expected = "Token @out(0) in task project:task cannot be used within task outputs."
        )]
        fn errors_for_out_func() {
            let sandbox = create_sandbox("file-group");
            let project_graph = create_project_graph([]);
            let project = create_project(sandbox.path());
            let mut task = create_task();

            task.outputs = vec![Output::TokenFunc("@out(0)".into())];

            let context = create_context(sandbox.path());
            let mut expander = TokenExpander::new(&project_graph, &project, &context);

            expander.expand_outputs(&task).unwrap();
        }

        #[test]
        #[should_panic(
            expected = "Token @meta(name) in task project:task cannot be used within task outputs."
        )]
        fn errors_for_meta_func() {
            let sandbox = create_sandbox("file-group");
            let project_graph = create_project_graph([]);
            let project = create_project(sandbox.path());
            let mut task = create_task();

            task.outputs = vec![Output::TokenFunc("@meta(name)".into())];

            let context = create_context(sandbox.path());
            let mut expander = TokenExpander::new(&project_graph, &project, &context);

            expander.expand_outputs(&task).unwrap();
        }

        #[test]
        #[should_panic(
            expected = "Token @envs(envs) in task project:task cannot be used within task outputs."
        )]
        fn errors_for_envs_func() {
            let sandbox = create_sandbox("file-group");
            let project_graph = create_project_graph([]);
            let project = create_project(sandbox.path());
            let mut task = create_task();

            task.outputs = vec![Output::TokenFunc("@envs(envs)".into())];

            let context = create_context(sandbox.path());
            let mut expander = TokenExpander::new(&project_graph, &project, &context);

            expander.expand_outputs(&task).unwrap();
        }

        #[test]
        fn converts_variables() {
            let sandbox = create_sandbox("file-group");
            let project_graph = create_project_graph([]);
            let project = create_project(sandbox.path());
            let mut task = create_task();

            task.outputs = vec![
                Output::File(stub_file_output("$task/file.txt")),
                Output::Glob(stub_glob_output("$task/files/**/*")),
                Output::File(stub_file_output("/cache/$target/file.txt")),
                Output::Glob(stub_glob_output("/cache/$target/files/**/*")),
            ];

            let context = create_context(sandbox.path());
            let mut expander = TokenExpander::new(&project_graph, &project, &context);

            assert_eq!(
                expander.expand_outputs(&task).unwrap(),
                ExpandedResult {
                    files_for_output: create_file_output_map(vec![
                        "project/source/task/file.txt",
                        "cache/project:task/file.txt",
                    ]),
                    globs_for_output: create_glob_output_map(vec![
                        "project/source/task/files/**/*",
                        "cache/project:task/files/**/*",
                    ]),
                    ..ExpandedResult::default()
                }
            );
        }

        #[test]
        fn converts_env_variables() {
            let sandbox = create_sandbox("file-group");
            let project_graph = create_project_graph([]);
            let project = create_project(sandbox.path());
            let mut task = create_task();

            task.env.insert("FOO".into(), Some("foo".into()));
            task.env.insert("BAR".into(), Some("bar".into()));

            task.outputs = vec![
                Output::File(stub_file_output("$FOO/file.txt")),
                Output::Glob(stub_glob_output("${BAR}/files/**/*")),
                Output::File(stub_file_output("/cache/$FOO/file.txt")),
                Output::Glob(stub_glob_output("/cache/${BAR}/files/**/*")),
            ];

            let context = create_context(sandbox.path());
            let mut expander = TokenExpander::new(&project_graph, &project, &context);

            assert_eq!(
                expander.expand_outputs(&task).unwrap(),
                ExpandedResult {
                    files_for_output: create_file_output_map(vec![
                        "project/source/foo/file.txt",
                        "cache/foo/file.txt",
                    ]),
                    globs_for_output: create_glob_output_map(vec![
                        "project/source/bar/files/**/*",
                        "cache/bar/files/**/*",
                    ]),
                    ..ExpandedResult::default()
                }
            );
        }

        // https://github.com/moonrepo/moon/issues/2818 (f4a2p6)
        #[test]
        fn doesnt_convert_env_variables_of_only_underscores() {
            let sandbox = create_sandbox("file-group");
            let project_graph = create_project_graph([]);
            let project = create_project(sandbox.path());
            let mut task = create_task();

            task.env.insert("_".into(), Some("moon".into()));
            task.env.insert("__".into(), Some("underscores".into()));

            task.outputs = vec![
                Output::File(stub_file_output("$__proto__.txt")),
                Output::File(stub_file_output("$_x/file.txt")),
            ];

            let context = create_context(sandbox.path());
            let mut expander = TokenExpander::new(&project_graph, &project, &context);

            assert_eq!(
                expander.expand_outputs(&task).unwrap(),
                ExpandedResult {
                    files_for_output: create_file_output_map(vec![
                        "project/source/$__proto__.txt",
                        "project/source/$_x/file.txt",
                    ]),
                    ..ExpandedResult::default()
                }
            );
        }
    }

    mod script {
        use super::*;

        #[test]
        fn passes_through() {
            let sandbox = create_empty_sandbox();
            let project_graph = create_project_graph([]);
            let project = create_project(sandbox.path());
            let mut task = create_task();

            task.script = Some("bin --foo -az bar".into());

            let context = create_context(sandbox.path());
            let mut expander = TokenExpander::new(&project_graph, &project, &context);

            assert_eq!(
                expander.expand_script(&mut task).unwrap(),
                "bin --foo -az bar"
            );
        }

        #[test]
        fn replaces_one_var() {
            let sandbox = create_empty_sandbox();
            let project_graph = create_project_graph([]);
            let project = create_project(sandbox.path());
            let mut task = create_task();

            task.script = Some("$project/bin --foo -az bar".into());

            let context = create_context(sandbox.path());
            let mut expander = TokenExpander::new(&project_graph, &project, &context);

            assert_eq!(
                expander.expand_script(&mut task).unwrap(),
                "project/bin --foo -az bar"
            );
        }

        #[test]
        fn replaces_two_vars() {
            let sandbox = create_empty_sandbox();
            let project_graph = create_project_graph([]);
            let project = create_project(sandbox.path());
            let mut task = create_task();

            task.script = Some("$project/bin/$task --foo -az bar".into());

            let context = create_context(sandbox.path());
            let mut expander = TokenExpander::new(&project_graph, &project, &context);

            assert_eq!(
                expander.expand_script(&mut task).unwrap(),
                "project/bin/task --foo -az bar"
            );
        }

        #[test]
        fn inherits_inputs_from_env_var() {
            let sandbox = create_empty_sandbox();
            let project_graph = create_project_graph([]);
            let project = create_project(sandbox.path());
            let mut task = create_task();

            task.script = Some("$FOO".into());
            task.options.infer_inputs = true;

            let context = create_context(sandbox.path());
            let mut expander = TokenExpander::new(&project_graph, &project, &context);

            assert_eq!(expander.expand_script(&mut task).unwrap(), "$FOO");
            assert_eq!(task.input_env, FxHashSet::from_iter(["FOO".into()]));
        }

        #[test]
        fn doesnt_inherit_inputs_from_env_var() {
            let sandbox = create_empty_sandbox();
            let project_graph = create_project_graph([]);
            let project = create_project(sandbox.path());
            let mut task = create_task();

            task.script = Some("$FOO".into());
            task.options.infer_inputs = false;

            let context = create_context(sandbox.path());
            let mut expander = TokenExpander::new(&project_graph, &project, &context);

            assert_eq!(expander.expand_script(&mut task).unwrap(), "$FOO");
            assert!(task.input_env.is_empty());
        }

        #[test]
        fn inherits_inputs_from_token_func() {
            let sandbox = create_sandbox("file-group");
            let project_graph = create_project_graph([]);
            let project = create_project(sandbox.path());
            let mut task = create_task();

            task.script = Some("bin @group(all)".into());
            task.options.infer_inputs = true;

            let context = create_context(sandbox.path());
            let mut expander = TokenExpander::new(&project_graph, &project, &context);

            assert_eq!(
                expander.expand_script(&mut task).unwrap(),
                "bin config.yml dir/subdir *.md **/*.json !node_modules/**/*"
            );
            assert_eq!(
                task.input_files,
                FxHashMap::from_iter([
                    ("project/source/config.yml".into(), TaskFileInput::default()),
                    ("project/source/dir/subdir".into(), TaskFileInput::default()),
                ])
            );
            assert_eq!(
                task.input_globs,
                FxHashMap::from_iter([
                    ("project/source/**/*.json".into(), TaskGlobInput::default()),
                    ("project/source/*.md".into(), TaskGlobInput::default()),
                    (
                        "!project/source/node_modules/**/*".into(),
                        TaskGlobInput::default()
                    ),
                ])
            );
        }

        #[test]
        fn doesnt_inherit_inputs_from_token_func() {
            let sandbox = create_sandbox("file-group");
            let project_graph = create_project_graph([]);
            let project = create_project(sandbox.path());
            let mut task = create_task();

            task.script = Some("bin @group(all)".into());
            task.options.infer_inputs = false;

            let context = create_context(sandbox.path());
            let mut expander = TokenExpander::new(&project_graph, &project, &context);

            assert_eq!(
                expander.expand_script(&mut task).unwrap(),
                "bin config.yml dir/subdir *.md **/*.json !node_modules/**/*"
            );
            assert!(task.input_files.is_empty());
            assert!(task.input_globs.is_empty());
        }

        #[test]
        fn supports_out_func() {
            let sandbox = create_sandbox("file-group");
            let project_graph = create_project_graph([]);
            let project = create_project(sandbox.path());
            let mut task = create_task();

            task.script = Some("bin --foo -az @out(0)".into());
            task.outputs = vec![Output::Glob(stub_glob_output("**/*.json"))];

            let context = create_context(sandbox.path());
            let mut expander = TokenExpander::new(&project_graph, &project, &context);

            assert_eq!(
                expander.expand_script(&mut task).unwrap(),
                "bin --foo -az **/*.json"
            );
        }

        #[test]
        fn supports_in_func() {
            let sandbox = create_sandbox("file-group");
            let project_graph = create_project_graph([]);
            let project = create_project(sandbox.path());
            let mut task = create_task();

            task.script = Some("bin --foo -az @in(0) @in(1)".into());
            task.inputs = vec![
                Input::parse("docs.md").unwrap(),
                Input::parse("other/file.json").unwrap(),
            ];

            let context = create_context(sandbox.path());
            let mut expander = TokenExpander::new(&project_graph, &project, &context);

            assert_eq!(
                expander.expand_script(&mut task).unwrap(),
                "bin --foo -az docs.md other/file.json"
            );
        }

        #[test]
        fn supports_meta_func() {
            let sandbox = create_empty_sandbox();
            let project_graph = create_project_graph([]);
            let mut project = create_project(sandbox.path());

            project
                .config
                .project
                .get_or_insert(Default::default())
                .title = Some("name".into());

            let mut task = create_task();

            task.script = Some("bin --name @meta(name)".into());

            let context = create_context(sandbox.path());
            let mut expander = TokenExpander::new(&project_graph, &project, &context);

            assert_eq!(
                expander.expand_script(&mut task).unwrap(),
                "bin --name name"
            );
        }
    }

    mod parent_traversal {
        use super::*;
        use moon_project::{FileGroup, Project};
        use std::path::Path;

        fn create_project_with_manifests(workspace_root: &Path) -> Project {
            let mut project = create_project(workspace_root);

            project.file_groups.insert(
                Id::raw("manifests"),
                FileGroup::new_with_source("manifests", [project.source.join(".../package.json")])
                    .unwrap(),
            );
            project
        }

        // Asserted on the error's message, as miette wraps panic messages on CI
        fn assert_parent_traversal_error(error: miette::Report, token: &str) {
            let message = error.to_string();

            assert!(
                message.contains(&format!(
                    "Token {token} in task project:task returned the parent traversal glob project/source/.../package.json"
                )),
                "{message}"
            );
        }

        #[test]
        fn supports_globs_func_in_inputs() {
            let sandbox = create_empty_sandbox();
            let project_graph = create_project_graph([]);
            let project = create_project_with_manifests(sandbox.path());
            let mut task = create_task();

            task.inputs = vec![Input::TokenFunc("@globs(manifests)".into())];

            let context = create_context(sandbox.path());
            let mut expander = TokenExpander::new(&project_graph, &project, &context);

            assert_eq!(
                expander.expand_inputs(&task).unwrap(),
                ExpandedResult {
                    globs: vec![WorkspaceRelativeGlob::from(
                        "project/source/.../package.json"
                    )],
                    ..ExpandedResult::default()
                }
            );
        }

        #[test]
        fn supports_files_func_in_args() {
            let sandbox = create_empty_sandbox();
            sandbox.create_file("package.json", "{}");
            sandbox.create_file("project/package.json", "{}");
            sandbox.create_file("project/source/package.json", "{}");
            sandbox.create_file("project/source/nested/package.json", "{}");
            sandbox.create_file("project/sibling/package.json", "{}");
            sandbox.create_file("other/package.json", "{}");

            let project_graph = create_project_graph([]);
            let project = create_project_with_manifests(sandbox.path());
            let mut task = create_task();

            task.args.push("@files(manifests)".into());

            let context = create_context(sandbox.path());
            let mut expander = TokenExpander::new(&project_graph, &project, &context);

            let mut args = expander.expand_args(&mut task).unwrap();
            args.sort();

            assert_eq!(
                args,
                vec![
                    path::normalize_separators("../../package.json"),
                    path::normalize_separators("../package.json"),
                    "package.json".to_owned(),
                ]
            );
        }

        #[test]
        fn errors_for_globs_func_in_args() {
            let sandbox = create_empty_sandbox();
            let project_graph = create_project_graph([]);
            let project = create_project_with_manifests(sandbox.path());
            let mut task = create_task();

            task.args.push("@globs(manifests)".into());

            let context = create_context(sandbox.path());
            let mut expander = TokenExpander::new(&project_graph, &project, &context);

            assert_parent_traversal_error(
                expander.expand_args(&mut task).unwrap_err(),
                "@globs(manifests)",
            );
        }

        #[test]
        fn errors_for_group_func_in_script() {
            let sandbox = create_empty_sandbox();
            let project_graph = create_project_graph([]);
            let project = create_project_with_manifests(sandbox.path());
            let mut task = create_task();

            task.script = Some("cat @group(manifests)".into());

            let context = create_context(sandbox.path());
            let mut expander = TokenExpander::new(&project_graph, &project, &context);

            assert_parent_traversal_error(
                expander.expand_script(&mut task).unwrap_err(),
                "@group(manifests)",
            );
        }

        #[test]
        fn errors_for_globs_func_in_env() {
            let sandbox = create_empty_sandbox();
            let project_graph = create_project_graph([]);
            let project = create_project_with_manifests(sandbox.path());
            let mut task = create_task();

            task.env
                .insert("GLOBS".into(), Some("@globs(manifests)".into()));

            let context = create_context(sandbox.path());
            let mut expander = TokenExpander::new(&project_graph, &project, &context);

            assert_parent_traversal_error(
                expander.expand_env(&mut task).unwrap_err(),
                "@globs(manifests)",
            );
        }

        #[test]
        fn errors_for_globs_func_in_outputs() {
            let sandbox = create_empty_sandbox();
            let project_graph = create_project_graph([]);
            let project = create_project_with_manifests(sandbox.path());
            let mut task = create_task();

            task.outputs = vec![Output::TokenFunc("@globs(manifests)".into())];

            let context = create_context(sandbox.path());
            let mut expander = TokenExpander::new(&project_graph, &project, &context);

            assert_parent_traversal_error(
                expander.expand_outputs(&task).unwrap_err(),
                "@globs(manifests)",
            );
        }

        #[test]
        fn errors_for_in_func_referencing_glob() {
            let sandbox = create_empty_sandbox();
            let project_graph = create_project_graph([]);
            let project = create_project_with_manifests(sandbox.path());
            let mut task = create_task();

            task.inputs = vec![Input::parse(".../package.json").unwrap()];
            task.args.push("@in(0)".into());

            let context = create_context(sandbox.path());
            let mut expander = TokenExpander::new(&project_graph, &project, &context);

            assert_parent_traversal_error(expander.expand_args(&mut task).unwrap_err(), "@in(0)");
        }
    }
}
