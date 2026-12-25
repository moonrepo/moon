mod utils;

use indexmap::IndexMap;
use moon_common::Id;
use moon_config::{
    FileGroupInput, FileGroupInputFormat, FilePath, Input, MergeStrategy, OneOrMany, Output,
    ProjectInput, TaskArgs, TaskCheck, TaskCheckConditionConfig, TaskCheckFingerprint,
    TaskCheckFingerprintConfig, TaskCheckRequirementConfig, TaskConfig, TaskDependency,
    TaskDependencyCacheStrategy, TaskDependencyConfig, TaskDependencyType, TaskOptionCache,
    TaskOptionOnFailure, TaskOptionRunInCI, TaskOptionsConfig, TaskOutputStyle, TaskType,
};
use moon_target::Target;
use schematic::{ConfigLoader as BaseLoader, RegexSetting};
use utils::*;

fn load_config_from_code(code: &str) -> miette::Result<TaskConfig> {
    Ok(BaseLoader::<TaskConfig>::new()
        .code(code, "config.yml")?
        .load()?
        .config)
}

mod task_config {
    use super::*;

    #[test]
    #[should_panic(
        expected = "unknown field `unknown`, expected one of `extends`, `description`, `command`, `args`, `checks`, `dependsOn`, `deps`, `env`, `inputs`, `outputs`, `options`, `preset`, `script`, `tags`, `toolchain`, `toolchains`, `type`"
    )]
    fn error_unknown_field() {
        test_parse_config("unknown: 123", load_config_from_code);
    }

    #[test]
    fn loads_defaults() {
        let config = test_parse_config("{}", load_config_from_code);

        assert_eq!(config.command, TaskArgs::Noop);
        assert_eq!(config.args, TaskArgs::Noop);
        assert_eq!(config.type_of, None);
    }

    #[test]
    fn can_extend() {
        let config = test_parse_config("extends: id", load_config_from_code);

        assert_eq!(config.extends, Some(Id::raw("id")));
    }

    mod command {
        use super::*;

        #[test]
        #[should_panic(expected = "failed to parse as any variant of PartialTaskArgs")]
        fn errors_on_invalid_type() {
            test_parse_config("command: 123", load_config_from_code);
        }

        #[test]
        #[should_panic(expected = "a command is required; use \"noop\" otherwise")]
        fn errors_for_empty_string() {
            test_parse_config("command: ''", load_config_from_code);
        }

        #[test]
        #[should_panic(expected = "a command is required; use \"noop\" otherwise")]
        fn errors_for_empty_list() {
            test_parse_config("command: []", load_config_from_code);
        }

        #[test]
        #[should_panic(expected = "a command is required; use \"noop\" otherwise")]
        fn errors_for_empty_list_arg() {
            test_parse_config("command: ['']", load_config_from_code);
        }

        #[test]
        fn parses_string() {
            let config = test_parse_config("command: bin", load_config_from_code);

            assert_eq!(config.command, TaskArgs::String("bin".into()));
        }

        #[test]
        fn parses_list() {
            let config = test_parse_config("command: [bin]", load_config_from_code);

            assert_eq!(config.command, TaskArgs::List(vec!["bin".into()]));
        }
    }

    mod args {
        use super::*;

        #[test]
        fn parses_string() {
            let config = test_parse_config("args: bin", load_config_from_code);

            assert_eq!(config.args, TaskArgs::String("bin".into()));
        }

        #[test]
        fn parses_list() {
            let config = test_parse_config("args: [bin]", load_config_from_code);

            assert_eq!(config.args, TaskArgs::List(vec!["bin".into()]));
        }

        #[test]
        fn supports_variants() {
            let config = test_parse_config(
                r"
args:
  - arg
  - -o
  - '@token(0)'
  - --opt
  - value
  - 'quoted arg'
",
                load_config_from_code,
            );

            assert_eq!(
                config.args,
                TaskArgs::List(vec![
                    "arg".into(),
                    "-o".into(),
                    "@token(0)".into(),
                    "--opt".into(),
                    "value".into(),
                    "quoted arg".into(),
                ])
            );
        }
    }

    mod deps {
        use super::*;

        #[test]
        fn supports_targets() {
            let config = test_parse_config(
                r"
deps:
  - task
  - project:task
  - ^:task
  - ~:task
",
                load_config_from_code,
            );

            assert_eq!(
                config.deps,
                Some(vec![
                    TaskDependency::Target(Target::parse("task").unwrap()),
                    TaskDependency::Target(Target::parse("project:task").unwrap()),
                    TaskDependency::Target(Target::parse("^:task").unwrap()),
                    TaskDependency::Target(Target::parse("~:task").unwrap()),
                ])
            );
        }

        #[test]
        fn supports_configs() {
            // TODO fix null handling in schematic
            let config = test_parse_config(
                r"
deps:
  - target: task
  - args: [a, b, c]
    target: project:task
  - env:
      FOO: abc
    target: ^:task
  - args:
      - a
      - b
      - c
    env:
      FOO: 'abc'
      # BAR: null
    target: ~:task
",
                load_config_from_code,
            );

            assert_eq!(
                config.deps,
                Some(vec![
                    TaskDependency::Object(TaskDependencyConfig {
                        args: vec![],
                        env: IndexMap::default(),
                        target: Target::parse("task").unwrap(),
                        optional: None,
                        cache_strategy: None,
                        type_of: TaskDependencyType::Required,
                    }),
                    TaskDependency::Object(TaskDependencyConfig {
                        args: vec!["a".into(), "b".into(), "c".into()],
                        env: IndexMap::default(),
                        target: Target::parse("project:task").unwrap(),
                        optional: None,
                        cache_strategy: None,
                        type_of: TaskDependencyType::Required,
                    }),
                    TaskDependency::Object(TaskDependencyConfig {
                        args: vec![],
                        env: IndexMap::from_iter([("FOO".into(), Some("abc".to_owned()))]),
                        target: Target::parse("^:task").unwrap(),
                        optional: None,
                        cache_strategy: None,
                        type_of: TaskDependencyType::Required,
                    }),
                    TaskDependency::Object(TaskDependencyConfig {
                        args: vec!["a".into(), "b".into(), "c".into()],
                        env: IndexMap::from_iter([
                            ("FOO".into(), Some("abc".to_owned())),
                            // ("BAR".into(), None)
                        ]),
                        target: Target::parse("~:task").unwrap(),
                        optional: None,
                        cache_strategy: None,
                        type_of: TaskDependencyType::Required,
                    }),
                ])
            );
        }

        #[test]
        #[should_panic(expected = "failed to parse as any variant of PartialTaskDependency")]
        fn errors_on_invalid_format() {
            test_parse_config("deps: ['bad target']", load_config_from_code);
        }

        #[test]
        #[should_panic(expected = "target scope not supported as a task dependency")]
        fn errors_on_all_scope() {
            test_parse_config("deps: [':task']", load_config_from_code);
        }

        #[test]
        #[should_panic(expected = "a target field is required")]
        fn errors_if_using_object_with_no_target() {
            test_parse_config(
                r"
deps:
  - args: [a, b, c]
",
                load_config_from_code,
            );
        }

        fn parse_first_dep_cache_strategy(yaml: &str) -> Option<TaskDependencyCacheStrategy> {
            let config = test_parse_config(yaml, load_config_from_code);
            let TaskDependency::Object(dep_config) = config.deps.unwrap().remove(0) else {
                panic!("Expected TaskDependency::Object");
            };
            dep_config.cache_strategy
        }

        #[test]
        fn supports_cache_strategy_hash() {
            assert_eq!(
                parse_first_dep_cache_strategy(
                    r"
deps:
  - target: project:task
    cacheStrategy: hash
"
                ),
                Some(TaskDependencyCacheStrategy::Hash)
            );
        }

        #[test]
        fn supports_cache_strategy_ignored() {
            assert_eq!(
                parse_first_dep_cache_strategy(
                    r"
deps:
  - target: project:task
    cacheStrategy: ignored
"
                ),
                Some(TaskDependencyCacheStrategy::Ignored)
            );
        }

        #[test]
        fn supports_cache_strategy_outputs() {
            assert_eq!(
                parse_first_dep_cache_strategy(
                    r"
deps:
  - target: project:task
    cacheStrategy: outputs
"
                ),
                Some(TaskDependencyCacheStrategy::Outputs)
            );
        }

        // Omitted YAML deserializes as `None`; the effective strategy is
        // resolved later during task expansion based on whether the dep
        // declares outputs.
        #[test]
        fn omitted_cache_strategy_deserializes_as_none() {
            assert_eq!(
                parse_first_dep_cache_strategy(
                    r"
deps:
  - target: project:task
"
                ),
                None
            );
        }

        fn parse_first_dep(yaml: &str) -> TaskDependency {
            let config = test_parse_config(yaml, load_config_from_code);

            config.deps.unwrap().remove(0)
        }

        fn parse_first_dep_type(yaml: &str) -> TaskDependencyType {
            let TaskDependency::Object(dep_config) = parse_first_dep(yaml) else {
                panic!("Expected TaskDependency::Object");
            };

            dep_config.type_of
        }

        #[test]
        fn supports_type_required() {
            assert_eq!(
                parse_first_dep_type(
                    r"
deps:
  - target: project:task
    type: required
"
                ),
                TaskDependencyType::Required
            );
        }

        #[test]
        fn supports_type_cleanup() {
            assert_eq!(
                parse_first_dep_type(
                    r"
deps:
  - target: project:task
    type: cleanup
"
                ),
                TaskDependencyType::Cleanup
            );
        }

        #[test]
        fn supports_type_wait() {
            assert_eq!(
                parse_first_dep_type(
                    r"
deps:
  - target: project:task
    type: wait
"
                ),
                TaskDependencyType::Wait
            );
        }

        #[test]
        fn omitted_type_defaults_to_required() {
            assert_eq!(
                parse_first_dep_type(
                    r"
deps:
  - target: project:task
"
                ),
                TaskDependencyType::Required
            );
        }

        #[test]
        fn string_dep_defaults_to_required() {
            assert_eq!(
                parse_first_dep(
                    r"
deps:
  - project:task
"
                )
                .into_config()
                .type_of,
                TaskDependencyType::Required
            );
        }

        // Dep de-duplication keys off the full struct `PartialEq`, so an
        // explicit `required` type must be identical to an omitted one.
        #[test]
        fn implicit_and_explicit_required_are_equal() {
            assert_eq!(
                parse_first_dep(
                    r"
deps:
  - target: a
"
                ),
                parse_first_dep(
                    r"
deps:
  - target: a
    type: required
"
                )
            );
        }

        #[test]
        fn serializes_default_type() {
            let dep = parse_first_dep(
                r"
deps:
  - target: project:task
",
            );

            assert_eq!(
                serde_json::to_string(&dep).unwrap(),
                r#"{"args":[],"env":{},"target":"project:task","type":"required"}"#
            );
        }

        #[test]
        fn serializes_non_default_type() {
            let dep = parse_first_dep(
                r"
deps:
  - target: project:task
    type: cleanup
",
            );

            assert_eq!(
                serde_json::to_string(&dep).unwrap(),
                r#"{"args":[],"env":{},"target":"project:task","type":"cleanup"}"#
            );
        }

        // The `TaskDependency` wrapper is untagged, so an invalid enum value
        // surfaces as a combined "any variant" failure.
        #[test]
        #[should_panic(expected = "failed to parse as any variant of PartialTaskDependency")]
        fn errors_on_invalid_type() {
            test_parse_config(
                r"
deps:
  - target: project:task
    type: pre
",
                load_config_from_code,
            );
        }

        #[test]
        #[should_panic(
            expected = "optional is not a supported dependency type; use the optional field instead"
        )]
        fn errors_on_optional_type() {
            test_parse_config(
                r"
deps:
  - target: project:task
    type: optional
",
                load_config_from_code,
            );
        }

        #[test]
        #[should_panic(
            expected = "a cache strategy of hash or outputs is only supported for required dependencies; use ignored instead"
        )]
        fn errors_on_hash_cache_strategy_with_cleanup_type() {
            test_parse_config(
                r"
deps:
  - target: project:task
    cacheStrategy: hash
    type: cleanup
",
                load_config_from_code,
            );
        }

        #[test]
        #[should_panic(
            expected = "a cache strategy of hash or outputs is only supported for required dependencies; use ignored instead"
        )]
        fn errors_on_outputs_cache_strategy_with_wait_type() {
            test_parse_config(
                r"
deps:
  - target: project:task
    cacheStrategy: outputs
    type: wait
",
                load_config_from_code,
            );
        }

        #[test]
        fn supports_ignored_cache_strategy_with_any_type() {
            for type_of in ["cleanup", "required", "wait"] {
                let config = test_parse_config(
                    &format!(
                        r"
deps:
  - target: project:task
    cacheStrategy: ignored
    type: {type_of}
"
                    ),
                    load_config_from_code,
                );

                assert_eq!(config.deps.unwrap().len(), 1);
            }
        }
    }

    mod env {
        use super::*;

        #[test]
        fn supports_null() {
            let config = test_parse_config(
                r"
env:
  FOO: 'abc'
  BAR: null
",
                load_config_from_code,
            );

            assert_eq!(
                config.env,
                Some(IndexMap::from_iter([
                    ("FOO".into(), Some("abc".to_owned())),
                    ("BAR".into(), None)
                ]))
            );
        }
    }

    mod inputs {
        use super::*;

        #[test]
        fn supports_path_patterns() {
            let config = test_parse_config(
                r"
inputs:
  - /ws/path
  - '/ws/glob/**/*'
  - '/!ws/glob/**/*'
  - proj/path
  - 'proj/glob/{a,b,c}'
  - '!proj/glob/{a,b,c}'
",
                load_config_from_code,
            );

            assert_eq!(
                config.inputs.unwrap(),
                vec![
                    Input::File(stub_file_input("/ws/path")),
                    Input::Glob(stub_glob_input("/ws/glob/**/*")),
                    Input::Glob(stub_glob_input("!/ws/glob/**/*")),
                    Input::File(stub_file_input("proj/path")),
                    Input::Glob(stub_glob_input("proj/glob/{a,b,c}")),
                    Input::Glob(stub_glob_input("!proj/glob/{a,b,c}")),
                ]
            );
        }

        #[test]
        fn supports_path_protocols() {
            let config = test_parse_config(
                r"
inputs:
  - file:///ws/path?match=a|b|c
  - 'glob:///ws/glob/**/*'
  - 'glob:///!ws/glob/**/*'
  - file://proj/path?optional
  - 'glob://proj/glob/{a,b,c}'
  - 'glob://!proj/glob/{a,b,c}?cache=false'
",
                load_config_from_code,
            );

            assert_eq!(
                config.inputs.unwrap(),
                vec![
                    Input::File({
                        let mut inner = stub_file_input("/ws/path");
                        inner.content = Some(RegexSetting::new("a|b|c").unwrap());
                        inner
                    }),
                    Input::Glob(stub_glob_input("/ws/glob/**/*")),
                    Input::Glob(stub_glob_input("!/ws/glob/**/*")),
                    Input::File({
                        let mut inner = stub_file_input("proj/path");
                        inner.optional = Some(true);
                        inner
                    }),
                    Input::Glob(stub_glob_input("proj/glob/{a,b,c}")),
                    Input::Glob({
                        let mut inner = stub_glob_input("!proj/glob/{a,b,c}");
                        inner.cache = false;
                        inner
                    }),
                ]
            );
        }

        #[test]
        fn supports_path_objects() {
            let config = test_parse_config(
                r"
inputs:
  - file: '/ws/path'
    content: 'a|b|c'
  - glob: '/ws/glob/**/*'
  - glob: '/!ws/glob/**/*'
  - file:  proj/path
    optional: true
  - glob: 'proj/glob/{a,b,c}'
  - glob: '!proj/glob/{a,b,c}'
    cache: false
",
                load_config_from_code,
            );

            assert_eq!(
                config.inputs.unwrap(),
                vec![
                    Input::File({
                        let mut inner = stub_file_input("/ws/path");
                        inner.content = Some(RegexSetting::new("a|b|c").unwrap());
                        inner
                    }),
                    Input::Glob(stub_glob_input("/ws/glob/**/*")),
                    Input::Glob(stub_glob_input("!/ws/glob/**/*")),
                    Input::File({
                        let mut inner = stub_file_input("proj/path");
                        inner.optional = Some(true);
                        inner
                    }),
                    Input::Glob(stub_glob_input("proj/glob/{a,b,c}")),
                    Input::Glob({
                        let mut inner = stub_glob_input("!proj/glob/{a,b,c}");
                        inner.cache = false;
                        inner
                    }),
                ]
            );
        }

        #[test]
        fn supports_mixing_path_formats() {
            let config = test_parse_config(
                r"
inputs:
  - file: '/ws/path'
    content: 'a|b|c'
  - '/ws/glob/**/*'
  - 'glob:///!ws/glob/**/*'
  - 'file://proj/path?optional'
  - 'proj/glob/{a,b,c}'
  - glob: '!proj/glob/{a,b,c}'
    cache: false
",
                load_config_from_code,
            );

            assert_eq!(
                config.inputs.unwrap(),
                vec![
                    Input::File({
                        let mut inner = stub_file_input("/ws/path");
                        inner.content = Some(RegexSetting::new("a|b|c").unwrap());
                        inner
                    }),
                    Input::Glob(stub_glob_input("/ws/glob/**/*")),
                    Input::Glob(stub_glob_input("!/ws/glob/**/*")),
                    Input::File({
                        let mut inner = stub_file_input("proj/path");
                        inner.optional = Some(true);
                        inner
                    }),
                    Input::Glob(stub_glob_input("proj/glob/{a,b,c}")),
                    Input::Glob({
                        let mut inner = stub_glob_input("!proj/glob/{a,b,c}");
                        inner.cache = false;
                        inner
                    }),
                ]
            );
        }

        #[test]
        fn supports_env_vars() {
            let config = test_parse_config(
                r"
inputs:
  - $FOO_BAR
  - $FOO_*
  - file/path
",
                load_config_from_code,
            );

            assert_eq!(
                config.inputs.unwrap(),
                vec![
                    Input::EnvVar("FOO_BAR".into()),
                    Input::EnvVarGlob("FOO_*".into()),
                    Input::File(stub_file_input("file/path")),
                ]
            );
        }

        #[test]
        fn supports_file_group_formats() {
            let config = test_parse_config(
                r"
inputs:
  - group://sources
  - group://sources?as=dirs
  - group: 'tests'
  - group: 'tests'
    as: 'files'
",
                load_config_from_code,
            );

            assert_eq!(
                config.inputs.unwrap(),
                vec![
                    Input::FileGroup(FileGroupInput {
                        group: Id::raw("sources"),
                        ..Default::default()
                    }),
                    Input::FileGroup(FileGroupInput {
                        group: Id::raw("sources"),
                        format: FileGroupInputFormat::Dirs,
                        affected_only: false,
                    }),
                    Input::FileGroup(FileGroupInput {
                        group: Id::raw("tests"),
                        ..Default::default()
                    }),
                    Input::FileGroup(FileGroupInput {
                        group: Id::raw("tests"),
                        format: FileGroupInputFormat::Files,
                        affected_only: false,
                    })
                ]
            );
        }

        #[test]
        fn supports_project_sources_formats() {
            let config = test_parse_config(
                r"
inputs:
  - project://a
  - project://b?filter=src/**
  - project: c
    fileGroup: sources
  - project: ^
",
                load_config_from_code,
            );

            assert_eq!(
                config.inputs.unwrap(),
                vec![
                    Input::Project(ProjectInput {
                        project: "a".into(),
                        ..Default::default()
                    }),
                    Input::Project(ProjectInput {
                        project: "b".into(),
                        filter: vec!["src/**".into()],
                        ..Default::default()
                    }),
                    Input::Project(ProjectInput {
                        project: "c".into(),
                        group: Some(Id::raw("sources")),
                        ..Default::default()
                    }),
                    Input::Project(ProjectInput {
                        project: "^".into(),
                        ..Default::default()
                    }),
                ]
            );
        }

        #[test]
        #[should_panic(expected = "failed to parse as any variant of PartialInputShape")]
        fn errors_for_invalid_type() {
            test_parse_config(
                r"
inputs:
  - 123
",
                load_config_from_code,
            );
        }

        #[test]
        #[should_panic(expected = "failed to parse as any variant of PartialInputShape")]
        fn errors_for_invalid_object_field() {
            test_parse_config(
                r"
inputs:
  - unknown: '*'
",
                load_config_from_code,
            );
        }
    }

    mod outputs {
        use super::*;

        #[test]
        fn supports_path_patterns() {
            let config = test_parse_config(
                r"
outputs:
  - /ws/path
  - '/ws/glob/**/*'
  # - '/!ws/glob/**/*'
  - proj/path
  - 'proj/glob/{a,b,c}'
  # - '!proj/glob/{a,b,c}'
",
                load_config_from_code,
            );

            assert_eq!(
                config.outputs.unwrap(),
                vec![
                    Output::File(stub_file_output("/ws/path")),
                    Output::Glob(stub_glob_output("/ws/glob/**/*")),
                    // Output::WorkspaceGlob("!ws/glob/**/*".into()),
                    Output::File(stub_file_output("proj/path")),
                    Output::Glob(stub_glob_output("proj/glob/{a,b,c}")),
                    // Output::ProjectGlob("!proj/glob/{a,b,c}".into()),
                ]
            );
        }

        #[test]
        #[should_panic(expected = "environment variable is not supported by itself")]
        fn errors_on_env_var() {
            test_parse_config(
                r"
outputs:
  - $FOO_BAR
  - file/path
",
                load_config_from_code,
            );
        }

        #[test]
        #[should_panic(expected = "failed to parse as any variant of PartialOutputShape")]
        fn errors_for_invalid_type() {
            test_parse_config(
                r"
outputs:
  - 123
",
                load_config_from_code,
            );
        }

        #[test]
        #[should_panic(expected = "failed to parse as any variant of PartialOutputShape")]
        fn errors_for_invalid_object_field() {
            test_parse_config(
                r"
outputs:
  - unknown: '*'
",
                load_config_from_code,
            );
        }
    }

    mod tags {
        use super::*;

        #[test]
        fn defaults_to_none() {
            let config = test_parse_config("{}", load_config_from_code);

            assert_eq!(config.tags, None);
        }

        #[test]
        fn parses_list() {
            let config = test_parse_config(
                r"
tags:
  - lint
  - check
",
                load_config_from_code,
            );

            assert_eq!(config.tags, Some(vec![Id::raw("lint"), Id::raw("check")]));
        }

        #[test]
        fn parses_empty_list() {
            let config = test_parse_config("tags: []", load_config_from_code);

            assert_eq!(config.tags, Some(vec![]));
        }

        #[test]
        #[should_panic(expected = "Invalid identifier format for `bad$tag`")]
        fn errors_on_invalid_id() {
            test_parse_config("tags: ['bad$tag']", load_config_from_code);
        }

        #[test]
        #[should_panic(expected = "expected a sequence")]
        fn errors_on_non_list() {
            test_parse_config("tags: lint", load_config_from_code);
        }
    }

    mod checks {
        use super::*;

        #[test]
        fn defaults_to_none() {
            let config = test_parse_config("{}", load_config_from_code);

            assert_eq!(config.checks, None);
        }

        #[test]
        fn parses_empty_list() {
            let config = test_parse_config("checks: []", load_config_from_code);

            assert_eq!(config.checks, Some(vec![]));
        }

        #[test]
        fn string_becomes_requirement() {
            let config = test_parse_config(
                r"
checks:
  - 'which cargo'
",
                load_config_from_code,
            );

            assert_eq!(
                config.checks,
                Some(vec![TaskCheck::Requirement(TaskCheckRequirementConfig {
                    script: "which cargo".into()
                })])
            );
        }

        #[test]
        fn multiple_strings() {
            let config = test_parse_config(
                r"
checks:
  - 'which cargo'
  - 'which node'
",
                load_config_from_code,
            );

            assert_eq!(
                config.checks,
                Some(vec![
                    TaskCheck::Requirement(TaskCheckRequirementConfig {
                        script: "which cargo".into()
                    }),
                    TaskCheck::Requirement(TaskCheckRequirementConfig {
                        script: "which node".into()
                    }),
                ])
            );
        }

        #[test]
        fn requirement_object() {
            let config = test_parse_config(
                r"
checks:
  - check: requirement
    script: 'which cargo'
",
                load_config_from_code,
            );

            assert_eq!(
                config.checks,
                Some(vec![TaskCheck::Requirement(TaskCheckRequirementConfig {
                    script: "which cargo".into()
                })])
            );
        }

        #[test]
        fn condition_object() {
            let config = test_parse_config(
                r"
checks:
  - check: condition
    script: 'test -f dist/index.js'
",
                load_config_from_code,
            );

            assert_eq!(
                config.checks,
                Some(vec![TaskCheck::Condition(TaskCheckConditionConfig {
                    script: "test -f dist/index.js".into()
                })])
            );
        }

        #[test]
        fn fingerprint_object() {
            let config = test_parse_config(
                r"
checks:
  - check: fingerprint
    script: 'rustc --version'
    hash: stdout
",
                load_config_from_code,
            );

            assert_eq!(
                config.checks,
                Some(vec![TaskCheck::Fingerprint(TaskCheckFingerprintConfig {
                    script: "rustc --version".into(),
                    hash: TaskCheckFingerprint::Stdout,
                })])
            );
        }

        #[test]
        fn fingerprint_hash_stderr() {
            let config = test_parse_config(
                r"
checks:
  - check: fingerprint
    script: 'rustc --version'
    hash: stderr
",
                load_config_from_code,
            );

            assert_eq!(
                config.checks,
                Some(vec![TaskCheck::Fingerprint(TaskCheckFingerprintConfig {
                    script: "rustc --version".into(),
                    hash: TaskCheckFingerprint::Stderr,
                })])
            );
        }

        #[test]
        fn fingerprint_hash_exit_code() {
            let config = test_parse_config(
                r"
checks:
  - check: fingerprint
    script: 'rustc --version'
    hash: exit-code
",
                load_config_from_code,
            );

            assert_eq!(
                config.checks,
                Some(vec![TaskCheck::Fingerprint(TaskCheckFingerprintConfig {
                    script: "rustc --version".into(),
                    hash: TaskCheckFingerprint::ExitCode,
                })])
            );
        }

        #[test]
        fn fingerprint_hash_boolean() {
            let config = test_parse_config(
                r"
checks:
  - check: fingerprint
    script: 'rustc --version'
    hash: true
",
                load_config_from_code,
            );

            assert_eq!(
                config.checks,
                Some(vec![TaskCheck::Fingerprint(TaskCheckFingerprintConfig {
                    script: "rustc --version".into(),
                    hash: TaskCheckFingerprint::Enabled(true),
                })])
            );
        }

        #[test]
        fn fingerprint_hash_defaults_to_enabled() {
            let config = test_parse_config(
                r"
checks:
  - check: fingerprint
    script: 'rustc --version'
",
                load_config_from_code,
            );

            assert_eq!(
                config.checks,
                Some(vec![TaskCheck::Fingerprint(TaskCheckFingerprintConfig {
                    script: "rustc --version".into(),
                    hash: TaskCheckFingerprint::Enabled(true),
                })])
            );
        }

        #[test]
        fn mixed_entries() {
            let config = test_parse_config(
                r"
checks:
  - 'which cargo'
  - check: condition
    script: 'test -f dist/index.js'
  - check: fingerprint
    script: 'rustc --version'
    hash: stdout
  - check: requirement
    script: 'node --version'
",
                load_config_from_code,
            );

            assert_eq!(
                config.checks,
                Some(vec![
                    TaskCheck::Requirement(TaskCheckRequirementConfig {
                        script: "which cargo".into()
                    }),
                    TaskCheck::Condition(TaskCheckConditionConfig {
                        script: "test -f dist/index.js".into()
                    }),
                    TaskCheck::Fingerprint(TaskCheckFingerprintConfig {
                        script: "rustc --version".into(),
                        hash: TaskCheckFingerprint::Stdout,
                    }),
                    TaskCheck::Requirement(TaskCheckRequirementConfig {
                        script: "node --version".into()
                    }),
                ])
            );
        }

        #[test]
        #[should_panic(expected = "a shell script is required for a task check")]
        fn errors_on_empty_string() {
            test_parse_config(
                r"
checks:
  - ''
",
                load_config_from_code,
            );
        }

        #[test]
        #[should_panic(expected = "a shell script is required for a task check")]
        fn errors_on_whitespace_string() {
            test_parse_config(
                r"
checks:
  - '   '
",
                load_config_from_code,
            );
        }

        #[test]
        #[should_panic(expected = "failed to parse as any variant of PartialTaskCheckShape")]
        fn errors_on_invalid_check_type() {
            test_parse_config(
                r"
checks:
  - check: unknown
    script: 'test'
",
                load_config_from_code,
            );
        }

        #[test]
        #[should_panic(expected = "expected a sequence")]
        fn errors_on_non_list() {
            test_parse_config("checks: 'which cargo'", load_config_from_code);
        }
    }

    mod type_of {
        use super::*;

        #[test]
        fn supports_variant() {
            let config = test_parse_config("type: build", load_config_from_code);

            assert_eq!(config.type_of, Some(TaskType::Build));
        }

        #[test]
        #[should_panic(
            expected = "unknown variant `cache`, expected one of `build`, `run`, `test`"
        )]
        fn errors_on_invalid_variant() {
            test_parse_config("type: cache", load_config_from_code);
        }
    }

    mod options {
        use super::*;

        #[test]
        fn loads_defaults() {
            let config = test_parse_config("{}", load_config_from_code);
            let opts = config.options;

            assert_eq!(opts.affected_files, None);
            assert_eq!(opts.env_file, None);
        }

        #[test]
        #[should_panic(expected = "unknown field `allowFailure`")]
        fn errors_on_removed_allow_failure() {
            test_parse_config("options:\n  allowFailure: true", load_config_from_code);
        }

        #[test]
        #[should_panic(expected = "unknown field `expectFailure`")]
        fn errors_on_removed_expect_failure() {
            test_parse_config("options:\n  expectFailure: true", load_config_from_code);
        }

        #[test]
        #[should_panic(
            expected = "failed to parse as any variant of PartialTaskOptionOnFailureEntry"
        )]
        fn errors_on_invalid_on_failure() {
            test_parse_config("options:\n  onFailure: fail", load_config_from_code);
        }

        #[test]
        fn can_set_options() {
            let config = test_parse_config(
                r"
options:
  cache: false
  onFailure: expect
  runDepsInParallel: false
  mergeDeps: replace
  mergeTags: replace
  outputStyle: stream
",
                load_config_from_code,
            );
            let opts = config.options;

            assert_eq!(opts.cache, Some(TaskOptionCache::Enabled(false)));
            assert_eq!(opts.on_failure, Some(TaskOptionOnFailure::Expect.into()));
            assert_eq!(opts.run_deps_in_parallel, Some(false));
            assert_eq!(opts.merge_deps, Some(MergeStrategy::Replace));
            assert_eq!(opts.merge_tags, Some(MergeStrategy::Replace));
            assert_eq!(opts.output_style, Some(TaskOutputStyle::Stream));
        }

        #[test]
        fn merge_tags_defaults_to_none() {
            let config = test_parse_config("{}", load_config_from_code);

            assert_eq!(config.options.merge_tags, None);
        }

        #[test]
        fn merge_tags_supports_all_strategies() {
            for (raw, expected) in [
                ("append", MergeStrategy::Append),
                ("prepend", MergeStrategy::Prepend),
                ("replace", MergeStrategy::Replace),
                ("preserve", MergeStrategy::Preserve),
            ] {
                let config = test_parse_config(
                    &format!("options:\n  mergeTags: {raw}"),
                    load_config_from_code,
                );
                assert_eq!(config.options.merge_tags, Some(expected));
            }
        }

        mod affected_files {
            use super::*;
            use moon_config::{
                GlobPath, PortablePath, TaskOptionAffectedFilesConfig,
                TaskOptionAffectedFilesEntry, TaskOptionAffectedFilesPattern,
            };

            #[test]
            fn can_use_true() {
                let config = test_parse_config(
                    r"
options:
  affectedFiles: true
",
                    load_config_from_code,
                );

                assert_eq!(
                    config.options.affected_files,
                    Some(TaskOptionAffectedFilesEntry::Pattern(
                        TaskOptionAffectedFilesPattern::Enabled(true)
                    ))
                );
            }

            #[test]
            fn can_use_true_object() {
                let config = test_parse_config(
                    r"
options:
  affectedFiles:
    filter: []
    pass: true
",
                    load_config_from_code,
                );

                assert_eq!(
                    config.options.affected_files,
                    Some(TaskOptionAffectedFilesEntry::Object(
                        TaskOptionAffectedFilesConfig {
                            pass: TaskOptionAffectedFilesPattern::Enabled(true),
                            pass_dot_when_no_results: Some(true),
                            ..Default::default()
                        }
                    ))
                );
            }

            #[test]
            fn can_use_false() {
                let config = test_parse_config(
                    r"
options:
  affectedFiles: false
",
                    load_config_from_code,
                );

                assert_eq!(
                    config.options.affected_files,
                    Some(TaskOptionAffectedFilesEntry::Pattern(
                        TaskOptionAffectedFilesPattern::Enabled(false)
                    ))
                );
            }

            #[test]
            fn can_use_false_object() {
                let config = test_parse_config(
                    r"
options:
  affectedFiles:
    filter: []
    pass: false
",
                    load_config_from_code,
                );

                assert_eq!(
                    config.options.affected_files,
                    Some(TaskOptionAffectedFilesEntry::Object(
                        TaskOptionAffectedFilesConfig {
                            pass: TaskOptionAffectedFilesPattern::Enabled(false),
                            pass_dot_when_no_results: Some(true),
                            ..Default::default()
                        }
                    ))
                );
            }

            #[test]
            fn can_set_args() {
                let config = test_parse_config(
                    r"
options:
  affectedFiles: args
",
                    load_config_from_code,
                );

                assert_eq!(
                    config.options.affected_files,
                    Some(TaskOptionAffectedFilesEntry::Pattern(
                        TaskOptionAffectedFilesPattern::Args
                    ))
                );
            }

            #[test]
            fn can_set_args_object() {
                let config = test_parse_config(
                    r"
options:
  affectedFiles:
    filter: []
    pass: args
",
                    load_config_from_code,
                );

                assert_eq!(
                    config.options.affected_files,
                    Some(TaskOptionAffectedFilesEntry::Object(
                        TaskOptionAffectedFilesConfig {
                            pass: TaskOptionAffectedFilesPattern::Args,
                            pass_dot_when_no_results: Some(true),
                            ..Default::default()
                        }
                    ))
                );
            }

            #[test]
            fn can_set_env() {
                let config = test_parse_config(
                    r"
options:
  affectedFiles: env
",
                    load_config_from_code,
                );

                assert_eq!(
                    config.options.affected_files,
                    Some(TaskOptionAffectedFilesEntry::Pattern(
                        TaskOptionAffectedFilesPattern::Env
                    ))
                );
            }

            #[test]
            fn can_set_env_object() {
                let config = test_parse_config(
                    r"
options:
  affectedFiles:
    filter: []
    pass: env
",
                    load_config_from_code,
                );

                assert_eq!(
                    config.options.affected_files,
                    Some(TaskOptionAffectedFilesEntry::Object(
                        TaskOptionAffectedFilesConfig {
                            pass: TaskOptionAffectedFilesPattern::Env,
                            pass_dot_when_no_results: Some(true),
                            ..Default::default()
                        }
                    ))
                );
            }

            #[test]
            fn can_set_object_fields() {
                let config = test_parse_config(
                    r"
options:
  affectedFiles:
    filter: ['**/*.ts']
    pass: args
    passInputsWhenNoMatch: true
",
                    load_config_from_code,
                );

                assert_eq!(
                    config.options.affected_files,
                    Some(TaskOptionAffectedFilesEntry::Object(
                        TaskOptionAffectedFilesConfig {
                            filter: vec![GlobPath::parse("**/*.ts").unwrap()],
                            ignore_project_boundary: None,
                            pass: TaskOptionAffectedFilesPattern::Args,
                            pass_inputs_when_no_match: Some(true),
                            pass_dot_when_no_results: Some(true),
                        }
                    ))
                );
            }

            #[test]
            fn defaults_filter_when_omitted() {
                let config = test_parse_config(
                    r"
options:
  affectedFiles:
    pass: args
",
                    load_config_from_code,
                );

                assert_eq!(
                    config.options.affected_files,
                    Some(TaskOptionAffectedFilesEntry::Object(
                        TaskOptionAffectedFilesConfig {
                            filter: vec![],
                            pass: TaskOptionAffectedFilesPattern::Args,
                            pass_dot_when_no_results: Some(true),
                            ..Default::default()
                        }
                    ))
                );
            }

            #[test]
            #[should_panic(
                expected = "failed to parse as any variant of PartialTaskOptionAffectedFilesEntry"
            )]
            fn errors_on_invalid_variant() {
                test_parse_config(
                    r"
options:
  affectedFiles: other
",
                    load_config_from_code,
                );
            }
        }

        mod cache {
            use super::*;

            #[test]
            fn can_set_local() {
                let config = test_parse_config(
                    r"
options:
  cache: local
",
                    load_config_from_code,
                );
                let opts = config.options;

                assert_eq!(opts.cache, Some(TaskOptionCache::Local));
            }

            #[test]
            fn can_set_remote() {
                let config = test_parse_config(
                    r"
options:
  cache: remote
",
                    load_config_from_code,
                );
                let opts = config.options;

                assert_eq!(opts.cache, Some(TaskOptionCache::Remote));
            }
        }

        mod on_failure {
            use super::*;
            use moon_config::TaskOptionOnFailureEntry;

            fn parse(value: &str) -> TaskOptionOnFailureEntry {
                test_parse_config(
                    &format!("options:\n  onFailure: {value}"),
                    load_config_from_code,
                )
                .options
                .on_failure
                .unwrap()
            }

            #[test]
            fn can_set_type() {
                assert_eq!(parse("allow"), TaskOptionOnFailure::Allow.into());
                assert_eq!(parse("expect"), TaskOptionOnFailure::Expect.into());
            }

            #[test]
            fn can_set_exit_codes() {
                let entry = parse("{ type: allow, exitCodes: [2, 4, 255] }");

                assert_eq!(entry.get_type(), TaskOptionOnFailure::Allow);
                assert_eq!(entry.get_exit_codes(), [2, 4, 255]);
            }

            #[test]
            fn can_set_object_without_exit_codes() {
                for type_of in [TaskOptionOnFailure::Allow, TaskOptionOnFailure::Expect] {
                    let entry = parse(&format!("{{ type: {type_of} }}"));

                    assert_eq!(entry.get_type(), type_of);
                    assert!(entry.get_exit_codes().is_empty());
                }
            }

            #[test]
            #[should_panic(expected = "type: this setting is required")]
            fn errors_without_type() {
                parse("{ exitCodes: [2] }");
            }

            #[test]
            #[should_panic(expected = "at least 1 exit code is required")]
            fn errors_on_empty_exit_codes() {
                parse("{ type: allow, exitCodes: [] }");
            }

            #[test]
            #[should_panic(expected = "an exit code of 0 is not a failure")]
            fn errors_on_zero_exit_code() {
                parse("{ type: allow, exitCodes: [2, 0] }");
            }

            #[test]
            #[should_panic(
                expected = "failed to parse as any variant of PartialTaskOptionOnFailureEntry"
            )]
            fn errors_on_out_of_range_exit_code() {
                parse("{ type: allow, exitCodes: [256] }");
            }

            #[test]
            #[should_panic(expected = "exit codes are only supported when the type is allow")]
            fn errors_on_exit_codes_with_expect() {
                parse("{ type: expect, exitCodes: [2] }");
            }
        }

        mod env_file {
            use super::*;
            use moon_config::TaskOptionEnvFile;

            #[test]
            fn can_use_true() {
                let config = test_parse_config(
                    r"
options:
  envFile: true
",
                    load_config_from_code,
                );

                assert_eq!(
                    config.options.env_file,
                    Some(TaskOptionEnvFile::Enabled(true))
                );
            }

            #[test]
            fn can_use_false() {
                let config = test_parse_config(
                    r"
options:
  envFile: false
",
                    load_config_from_code,
                );

                assert_eq!(
                    config.options.env_file,
                    Some(TaskOptionEnvFile::Enabled(false))
                );
            }

            #[test]
            fn can_set_project_path() {
                let config = test_parse_config(
                    r"
options:
  envFile: .env.file
",
                    load_config_from_code,
                );

                assert_eq!(
                    config.options.env_file,
                    Some(TaskOptionEnvFile::File(FilePath(".env.file".into())))
                );
            }

            #[test]
            fn can_set_workspace_path() {
                let config = test_parse_config(
                    r"
options:
  envFile: /.env.file
",
                    load_config_from_code,
                );

                assert_eq!(
                    config.options.env_file,
                    Some(TaskOptionEnvFile::File(FilePath("/.env.file".into())))
                );
            }

            #[test]
            fn can_set_a_list() {
                let config = test_parse_config(
                    r"
options:
  envFile: [.env.file, /.env.shared]
",
                    load_config_from_code,
                );

                assert_eq!(
                    config.options.env_file,
                    Some(TaskOptionEnvFile::Files(vec![
                        FilePath(".env.file".into()),
                        FilePath("/.env.shared".into())
                    ]))
                );
            }

            #[test]
            #[should_panic(expected = "failed to parse as any variant of PartialTaskOptionEnvFile")]
            fn errors_on_glob() {
                test_parse_config(
                    r"
options:
  envFile: .env.*
",
                    load_config_from_code,
                );
            }

            //             #[test]
            //             #[should_panic(expected = "environment variables are not supported")]
            //             fn errors_on_env_var() {
            //                 test_parse_config(
            //                     r"
            // options:
            //   envFile: $ENV_VAR
            // ",
            //                     load_config_from_code,
            //                 );
            //             }
        }

        mod env_override {
            use super::*;
            use moon_config::TaskOptionEnvOverride;

            #[test]
            fn supports_bool() {
                let config = test_parse_config(
                    r"
options:
  envOverride: true
",
                    load_config_from_code,
                );

                assert_eq!(
                    config.options.env_override,
                    Some(TaskOptionEnvOverride::Enabled(true))
                );
            }

            #[test]
            fn supports_list() {
                let config = test_parse_config(
                    r"
options:
  envOverride: ['NODE_ENV', 'TZ']
",
                    load_config_from_code,
                );

                assert_eq!(
                    config.options.env_override,
                    Some(TaskOptionEnvOverride::Keys(vec![
                        "NODE_ENV".into(),
                        "TZ".into()
                    ]))
                );
            }

            #[test]
            #[should_panic(expected = "PATH cannot be overridden")]
            fn errors_for_path() {
                test_parse_config(
                    r"
options:
  envOverride: ['Path']
",
                    load_config_from_code,
                );
            }

            #[test]
            #[should_panic(expected = "an empty variable name is not supported")]
            fn errors_for_empty_name() {
                test_parse_config(
                    r"
options:
  envOverride: ['']
",
                    load_config_from_code,
                );
            }

            #[test]
            fn never_overrides_path() {
                for value in [
                    TaskOptionEnvOverride::Enabled(true),
                    TaskOptionEnvOverride::Keys(vec!["PATH".into()]),
                ] {
                    assert!(!value.should_override("PATH"));
                    assert!(!value.should_override("Path"));
                }

                assert!(TaskOptionEnvOverride::Enabled(true).should_override("TZ"));
                assert!(!TaskOptionEnvOverride::Enabled(false).should_override("TZ"));
                assert!(
                    !TaskOptionEnvOverride::Keys(vec!["NODE_ENV".into()]).should_override("TZ")
                );
            }
        }

        mod lock {
            use super::*;
            use moon_config::{TaskOptionLock, TaskOptionLockScope};

            #[test]
            #[should_panic(expected = "unknown field `mutex`")]
            fn errors_on_removed_mutex() {
                test_parse_config("options:\n  mutex: lock", load_config_from_code);
            }

            #[test]
            fn supports_file() {
                let config = test_parse_config(
                    "options:\n  lock:\n    type: file\n    name: db",
                    load_config_from_code,
                );

                assert_eq!(
                    config.options.lock,
                    Some(TaskOptionLock::File {
                        name: "db".into(),
                        scope: TaskOptionLockScope::Workspace
                    })
                );
            }

            #[test]
            fn supports_file_scope() {
                let config = test_parse_config(
                    "options:\n  lock:\n    type: file\n    name: db\n    scope: repository",
                    load_config_from_code,
                );

                assert_eq!(
                    config.options.lock,
                    Some(TaskOptionLock::File {
                        name: "db".into(),
                        scope: TaskOptionLockScope::Repository
                    })
                );
            }

            #[test]
            #[should_panic(expected = "unknown variant `machine`")]
            fn errors_on_unknown_scope() {
                test_parse_config(
                    "options:\n  lock:\n    type: file\n    name: db\n    scope: machine",
                    load_config_from_code,
                );
            }

            #[test]
            #[should_panic(expected = "unknown field `scope`")]
            fn errors_on_scope_for_mutex() {
                test_parse_config(
                    "options:\n  lock:\n    type: mutex\n    name: db\n    scope: repository",
                    load_config_from_code,
                );
            }

            #[test]
            fn supports_mutex() {
                let config = test_parse_config(
                    "options:\n  lock:\n    type: mutex\n    name: db",
                    load_config_from_code,
                );

                assert_eq!(
                    config.options.lock,
                    Some(TaskOptionLock::Mutex { name: "db".into() })
                );
            }

            #[test]
            fn supports_semaphore() {
                let config = test_parse_config(
                    "options:\n  lock:\n    type: semaphore\n    name: db\n    permits: 3",
                    load_config_from_code,
                );

                assert_eq!(
                    config.options.lock,
                    Some(TaskOptionLock::Semaphore {
                        name: "db".into(),
                        permits: 3
                    })
                );
            }

            #[test]
            fn semaphore_defaults_to_8_permits() {
                let config = test_parse_config(
                    "options:\n  lock:\n    type: semaphore\n    name: db",
                    load_config_from_code,
                );

                assert_eq!(
                    config.options.lock,
                    Some(TaskOptionLock::Semaphore {
                        name: "db".into(),
                        permits: 8
                    })
                );
            }

            #[test]
            #[should_panic(
                expected = "options.lock.semaphore.permits: a semaphore requires at least 1 permit"
            )]
            fn errors_on_zero_permits() {
                test_parse_config(
                    "options:\n  lock:\n    type: semaphore\n    name: db\n    permits: 0",
                    load_config_from_code,
                );
            }

            #[test]
            #[should_panic(expected = "unknown field `permits`")]
            fn errors_on_permits_for_mutex() {
                test_parse_config(
                    "options:\n  lock:\n    type: mutex\n    name: db\n    permits: 2",
                    load_config_from_code,
                );
            }

            #[test]
            #[should_panic(expected = "unknown variant `rwlock`")]
            fn errors_on_unknown_type() {
                test_parse_config(
                    "options:\n  lock:\n    type: rwlock\n    name: db",
                    load_config_from_code,
                );
            }

            #[test]
            #[should_panic(expected = "missing field `type`")]
            fn errors_on_missing_type() {
                test_parse_config("options:\n  lock:\n    name: db", load_config_from_code);
            }

            #[test]
            #[should_panic(expected = "options.lock.mutex.name: this setting is required")]
            fn errors_on_missing_name() {
                test_parse_config("options:\n  lock:\n    type: mutex", load_config_from_code);
            }

            #[test]
            #[should_panic(expected = "options.lock.file.name: must not be empty")]
            fn errors_on_empty_name() {
                test_parse_config(
                    "options:\n  lock:\n    type: file\n    name: ''",
                    load_config_from_code,
                );
            }

            #[test]
            #[should_panic(expected = "invalid type: string \"db\"")]
            fn errors_on_string() {
                test_parse_config("options:\n  lock: db", load_config_from_code);
            }

            #[test]
            fn returns_name_and_type() {
                for (lock, kind) in [
                    (
                        TaskOptionLock::File {
                            name: "a".into(),
                            scope: TaskOptionLockScope::Workspace,
                        },
                        "file",
                    ),
                    (TaskOptionLock::Mutex { name: "a".into() }, "mutex"),
                    (
                        TaskOptionLock::Semaphore {
                            name: "a".into(),
                            permits: 1,
                        },
                        "semaphore",
                    ),
                ] {
                    assert_eq!(lock.get_name(), "a");
                    assert_eq!(lock.get_type(), kind);
                }
            }
        }

        mod interactive {
            use super::*;

            #[test]
            #[should_panic(expected = "an interactive task cannot be persistent")]
            fn errors_if_persistent() {
                test_parse_config(
                    r"
options:
  interactive: true
  persistent: true
",
                    load_config_from_code,
                );
            }
        }

        // https://github.com/moonrepo/moon/issues/2818 (zqwwd3)
        mod timeout {
            use super::*;

            #[test]
            fn supports_up_to_1_week() {
                for value in [0, 1, 120, 86400, 604800] {
                    let config = test_parse_config(
                        &format!("options:\n  timeout: {value}\n"),
                        load_config_from_code,
                    );

                    assert_eq!(config.options.timeout, Some(value));
                }
            }

            #[test]
            #[should_panic(expected = "a timeout of 604801 seconds is greater than the maximum")]
            fn errors_if_greater_than_1_week() {
                test_parse_config("options:\n  timeout: 604801\n", load_config_from_code);
            }

            // Would be silently capped by the timer, at 30 years
            #[test]
            #[should_panic(expected = "a timeout of 10000000000 seconds is greater than")]
            fn errors_if_no_timer_can_hold_it() {
                test_parse_config("options:\n  timeout: 10000000000\n", load_config_from_code);
            }

            #[test]
            #[should_panic(expected = "a timeout of 18446744073709551615 seconds is greater")]
            fn errors_if_max_integer() {
                test_parse_config(
                    "options:\n  timeout: 18446744073709551615\n",
                    load_config_from_code,
                );
            }
        }

        mod os {
            use super::*;
            use moon_config::TaskOperatingSystem;

            #[test]
            fn can_set_one() {
                let config = test_parse_config(
                    r"
options:
  os: windows
",
                    load_config_from_code,
                );

                assert_eq!(
                    config.options.os,
                    Some(OneOrMany::One(TaskOperatingSystem::Windows))
                );
            }

            #[test]
            fn can_set_many() {
                let config = test_parse_config(
                    r"
options:
  os: [linux, macos]
",
                    load_config_from_code,
                );

                assert_eq!(
                    config.options.os,
                    Some(OneOrMany::Many(vec![
                        TaskOperatingSystem::Linux,
                        TaskOperatingSystem::Macos
                    ]))
                );
            }

            #[test]
            #[should_panic(
                expected = "failed to parse as a single value, or a list of multiple values"
            )]
            fn errors_for_unknown() {
                test_parse_config(
                    r"
options:
  os: unknown
",
                    load_config_from_code,
                );
            }
        }
    }

    #[test]
    fn supports_hcl() {
        load_task_config_in_format("hcl");
    }

    #[test]
    fn supports_pkl() {
        load_task_config_in_format("pkl");
    }

    #[test]
    fn supports_toml() {
        load_task_config_in_format("toml");
    }
}

mod full_struct_serde {
    use super::*;

    #[test]
    fn serializes_renamed_fields_with_config_keys() {
        let config = TaskConfig {
            type_of: Some(TaskType::Build),
            options: TaskOptionsConfig {
                run_in_ci: Some(TaskOptionRunInCI::Always),
                ..Default::default()
            },
            ..Default::default()
        };

        let json = serde_json::to_value(&config).unwrap();

        assert_eq!(json["type"], "build");
        assert!(json.get("typeOf").is_none());
        assert!(json["options"].get("runInCI").is_some());
        assert!(json["options"].get("runInCi").is_none());

        // Round-trips without losing renamed fields (workspace graph cache)
        let parsed: TaskConfig = serde_json::from_value(json).unwrap();

        assert_eq!(parsed, config);
    }
}
