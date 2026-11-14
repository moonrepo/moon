use moon_common::Id;
use moon_common::path::WorkspaceRelativePathBuf;
use moon_config::{
    DependencyScope, DependencySource, EnvMap, LanguageType, ProjectDependencyConfig, TaskArgs,
    TaskConfig,
};
use moon_file_group::FileGroup;
use moon_project::{Project, ProjectAlias};
use moon_project_builder::ProjectBuilder;
use moon_test_utils::WorkspaceMocker;
use starbase_sandbox::create_sandbox;
use std::collections::BTreeMap;
use std::path::Path;

struct ProjectBuilderContainer {
    pub mocker: WorkspaceMocker,
}

impl ProjectBuilderContainer {
    pub fn new(root: &Path) -> Self {
        Self {
            mocker: WorkspaceMocker::new(root)
                .with_all_toolchains()
                .with_global_envs(),
        }
    }

    pub fn inherit_global_tasks(mut self) -> Self {
        self.mocker = self.mocker.load_inherited_tasks_from("global");
        self
    }

    pub async fn build_project(&self, id: &str) -> Project {
        self.mocker.build_project(id).await
    }

    pub async fn build_project_with(
        &self,
        id: &str,
        op: impl FnMut(&mut ProjectBuilder),
    ) -> Project {
        self.mocker.build_project_with(id, op).await
    }
}

async fn build_project(id: &str, root: &Path) -> Project {
    ProjectBuilderContainer::new(root)
        .inherit_global_tasks()
        .build_project(id)
        .await
}

async fn build_project_without_inherited(id: &str, root: &Path) -> Project {
    ProjectBuilderContainer::new(root).build_project(id).await
}

async fn build_lang_project(id: &str) -> Project {
    build_project_without_inherited(id, create_sandbox("langs").path()).await
}

mod project_builder {
    use super::*;

    #[tokio::test(flavor = "multi_thread")]
    async fn sets_common_fields() {
        let sandbox = create_sandbox("builder");
        let project = build_project_without_inherited("baz", sandbox.path()).await;

        assert_eq!(project.id, Id::raw("baz"));
        assert_eq!(project.source, WorkspaceRelativePathBuf::from("baz"));
        assert_eq!(project.root, sandbox.path().join("baz"));
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn builds_depends_on() {
        let sandbox = create_sandbox("builder");
        let project = build_project_without_inherited("baz", sandbox.path()).await;

        assert_eq!(
            project.dependencies,
            vec![
                ProjectDependencyConfig {
                    id: "foo".try_into().unwrap(),
                    source: DependencySource::Explicit,
                    scope: DependencyScope::Development,
                    ..Default::default()
                },
                ProjectDependencyConfig {
                    id: "bar".try_into().unwrap(),
                    source: DependencySource::Explicit,
                    ..Default::default()
                },
            ]
        );
    }

    // Tasks are tested heavily in the tasks-builder crate
    #[tokio::test(flavor = "multi_thread")]
    async fn builds_tasks() {
        let sandbox = create_sandbox("builder");
        let container = ProjectBuilderContainer::new(sandbox.path()).inherit_global_tasks();
        let a = container.build_project("foo").await;
        let b = container.build_project("bar").await;
        let c = container.build_project("baz").await;

        assert_eq!(a.tasks.len(), 4);
        assert_eq!(b.tasks.len(), 3);
        assert_eq!(c.tasks.len(), 5);
    }

    mod file_groups {
        use super::*;

        #[tokio::test(flavor = "multi_thread")]
        async fn inherits_from_global_when_no_local() {
            let sandbox = create_sandbox("builder");
            let project = build_project("foo", sandbox.path()).await;

            assert_eq!(
                project.file_groups,
                BTreeMap::from_iter([
                    (
                        "sources".try_into().unwrap(),
                        FileGroup::new_with_source(
                            "sources",
                            [
                                WorkspaceRelativePathBuf::from("foo/global"),
                                WorkspaceRelativePathBuf::from("foo/node")
                            ]
                        )
                        .unwrap()
                    ),
                    (
                        "tests".try_into().unwrap(),
                        FileGroup::new_with_source(
                            "tests",
                            [WorkspaceRelativePathBuf::from("foo/global")]
                        )
                        .unwrap()
                    ),
                    (
                        "other".try_into().unwrap(),
                        FileGroup::new_with_source(
                            "other",
                            [WorkspaceRelativePathBuf::from("foo/global")]
                        )
                        .unwrap()
                    )
                ])
            );
        }

        #[tokio::test(flavor = "multi_thread")]
        async fn inherits_from_global_and_merges_with_local() {
            let sandbox = create_sandbox("builder");
            let project = build_project("bar", sandbox.path()).await;

            assert_eq!(
                project.file_groups,
                BTreeMap::from_iter([
                    (
                        "sources".try_into().unwrap(),
                        FileGroup::new_with_source(
                            "sources",
                            // Not node since the language is rust
                            [WorkspaceRelativePathBuf::from("bar/global")]
                        )
                        .unwrap()
                    ),
                    (
                        "tests".try_into().unwrap(),
                        FileGroup::new_with_source(
                            "tests",
                            [WorkspaceRelativePathBuf::from("bar/global")]
                        )
                        .unwrap()
                    ),
                    (
                        "other".try_into().unwrap(),
                        FileGroup::new_with_source(
                            "other",
                            [
                                // Inherits global
                                WorkspaceRelativePathBuf::from("bar/global"),
                                WorkspaceRelativePathBuf::from("bar/bar")
                            ]
                        )
                        .unwrap()
                    )
                ])
            );
        }

        #[tokio::test(flavor = "multi_thread")]
        async fn replace_strategy_overrides_globals_per_group() {
            let sandbox = create_sandbox("builder");
            let project = build_project("merge-replace", sandbox.path()).await;

            assert_eq!(
                project.file_groups,
                BTreeMap::from_iter([
                    (
                        "sources".try_into().unwrap(),
                        FileGroup::new_with_source(
                            "sources",
                            // Local replaces the inherited group
                            [WorkspaceRelativePathBuf::from("merge-replace/replaced")]
                        )
                        .unwrap()
                    ),
                    (
                        "tests".try_into().unwrap(),
                        FileGroup::new_with_source(
                            "tests",
                            // Inherited only groups are kept
                            [WorkspaceRelativePathBuf::from("merge-replace/global")]
                        )
                        .unwrap()
                    ),
                    (
                        // An empty local list clears the group
                        "other".try_into().unwrap(),
                        FileGroup::new("other").unwrap()
                    )
                ])
            );
        }

        #[tokio::test(flavor = "multi_thread")]
        async fn replace_strategy_applies_across_inherited_layers() {
            let sandbox = create_sandbox("builder");
            let project = build_project("merge-replace-layers", sandbox.path()).await;

            assert_eq!(
                project.file_groups,
                BTreeMap::from_iter([
                    (
                        "sources".try_into().unwrap(),
                        FileGroup::new_with_source(
                            "sources",
                            // The last inherited layer wins
                            [WorkspaceRelativePathBuf::from("merge-replace-layers/node")]
                        )
                        .unwrap()
                    ),
                    (
                        "tests".try_into().unwrap(),
                        FileGroup::new_with_source(
                            "tests",
                            [WorkspaceRelativePathBuf::from(
                                "merge-replace-layers/global"
                            )]
                        )
                        .unwrap()
                    ),
                    (
                        "other".try_into().unwrap(),
                        FileGroup::new_with_source(
                            "other",
                            [WorkspaceRelativePathBuf::from(
                                "merge-replace-layers/global"
                            )]
                        )
                        .unwrap()
                    )
                ])
            );
        }

        #[tokio::test(flavor = "multi_thread")]
        async fn prepend_strategy_puts_local_before_globals() {
            let sandbox = create_sandbox("builder");
            let project = build_project("merge-prepend", sandbox.path()).await;

            assert_eq!(
                project.file_groups,
                BTreeMap::from_iter([
                    (
                        "sources".try_into().unwrap(),
                        FileGroup::new_with_source(
                            "sources",
                            [WorkspaceRelativePathBuf::from("merge-prepend/global")]
                        )
                        .unwrap()
                    ),
                    (
                        "tests".try_into().unwrap(),
                        FileGroup::new_with_source(
                            "tests",
                            [WorkspaceRelativePathBuf::from("merge-prepend/global")]
                        )
                        .unwrap()
                    ),
                    (
                        "other".try_into().unwrap(),
                        FileGroup::new_with_source(
                            "other",
                            // Local first, then inherited
                            [
                                WorkspaceRelativePathBuf::from("merge-prepend/local"),
                                WorkspaceRelativePathBuf::from("merge-prepend/global")
                            ]
                        )
                        .unwrap()
                    )
                ])
            );
        }

        #[tokio::test(flavor = "multi_thread")]
        async fn preserve_strategy_keeps_first_definition() {
            let sandbox = create_sandbox("builder");
            let project = build_project("merge-preserve", sandbox.path()).await;

            assert_eq!(
                project.file_groups,
                BTreeMap::from_iter([
                    (
                        "sources".try_into().unwrap(),
                        FileGroup::new_with_source(
                            "sources",
                            [WorkspaceRelativePathBuf::from("merge-preserve/global")]
                        )
                        .unwrap()
                    ),
                    (
                        "tests".try_into().unwrap(),
                        FileGroup::new_with_source(
                            "tests",
                            [WorkspaceRelativePathBuf::from("merge-preserve/global")]
                        )
                        .unwrap()
                    ),
                    (
                        "other".try_into().unwrap(),
                        FileGroup::new_with_source(
                            "other",
                            // The inherited group was defined first, so wins
                            [WorkspaceRelativePathBuf::from("merge-preserve/global")]
                        )
                        .unwrap()
                    ),
                    (
                        "extra".try_into().unwrap(),
                        FileGroup::new_with_source(
                            "extra",
                            // Local is the only definition, so is kept
                            [WorkspaceRelativePathBuf::from("merge-preserve/fresh")]
                        )
                        .unwrap()
                    )
                ])
            );
        }
    }

    mod env {
        use super::*;

        #[tokio::test(flavor = "multi_thread")]
        async fn appends_local_after_global_by_default() {
            let sandbox = create_sandbox("builder");
            let project = build_project("env-append", sandbox.path()).await;

            assert_eq!(
                project.config.env,
                EnvMap::from_iter([
                    ("GLOBAL".into(), Some("all".to_owned())),
                    // Local wins on conflicting keys
                    ("SHARED".into(), Some("local".to_owned())),
                    ("LOCAL".into(), Some("yes".to_owned())),
                ])
            );

            // And tasks receive the merged env
            let task = project.tasks.get("global-unknown").unwrap();

            assert_eq!(task.env.get("GLOBAL"), Some(&Some("all".to_owned())));
            assert_eq!(task.env.get("LOCAL"), Some(&Some("yes".to_owned())));
        }

        #[tokio::test(flavor = "multi_thread")]
        async fn merges_across_inherited_layers_when_no_local() {
            let sandbox = create_sandbox("builder");
            let project = build_project("env-layers", sandbox.path()).await;

            assert_eq!(
                project.config.env,
                EnvMap::from_iter([
                    ("GLOBAL".into(), Some("all".to_owned())),
                    // The node layer wins over the all layer
                    ("SHARED".into(), Some("node".to_owned())),
                ])
            );
        }

        #[tokio::test(flavor = "multi_thread")]
        async fn replace_strategy_uses_only_local() {
            let sandbox = create_sandbox("builder");
            let project = build_project("env-replace", sandbox.path()).await;

            assert_eq!(
                project.config.env,
                EnvMap::from_iter([("ONLY".into(), Some("local".to_owned()))])
            );
        }

        #[tokio::test(flavor = "multi_thread")]
        async fn preserve_strategy_keeps_first_definition() {
            let sandbox = create_sandbox("builder");
            let project = build_project("env-preserve", sandbox.path()).await;

            // The first inherited map wins entirely, locals are ignored
            assert_eq!(
                project.config.env,
                EnvMap::from_iter([
                    ("GLOBAL".into(), Some("all".to_owned())),
                    ("SHARED".into(), Some("all".to_owned())),
                ])
            );
        }

        #[tokio::test(flavor = "multi_thread")]
        async fn prepend_strategy_favors_inherited_values() {
            let sandbox = create_sandbox("builder");
            let project = build_project("env-prepend", sandbox.path()).await;

            assert_eq!(
                project.config.env,
                EnvMap::from_iter([
                    ("GLOBAL".into(), Some("all".to_owned())),
                    // Inherited wins on conflicting keys
                    ("SHARED".into(), Some("all".to_owned())),
                    // But local only keys are kept
                    ("LOCAL".into(), Some("yes".to_owned())),
                ])
            );
        }
    }

    mod language_detect {
        use super::*;

        #[tokio::test(flavor = "multi_thread")]
        async fn inherits_from_config() {
            let sandbox = create_sandbox("builder");
            let project = build_project_without_inherited("bar", sandbox.path()).await;

            assert_eq!(project.language, LanguageType::Rust);
        }

        #[tokio::test(flavor = "multi_thread")]
        async fn detects_from_env() {
            let sandbox = create_sandbox("builder");
            let project = build_project_without_inherited("qux", sandbox.path()).await;

            assert_eq!(project.language, LanguageType::TypeScript);
        }

        #[tokio::test(flavor = "multi_thread")]
        async fn detects_bash() {
            let project = build_lang_project("bash").await;

            assert_eq!(project.language, LanguageType::Bash);
            assert_eq!(project.toolchains, vec![Id::raw("system")]);
        }

        #[tokio::test(flavor = "multi_thread")]
        async fn detects_batch() {
            let project = build_lang_project("batch").await;

            assert_eq!(project.language, LanguageType::Batch);
            assert_eq!(project.toolchains, vec![Id::raw("system")]);
        }

        #[tokio::test(flavor = "multi_thread")]
        async fn detects_bun() {
            let project = build_lang_project("bun").await;

            assert_eq!(project.language, LanguageType::JavaScript);
            assert_eq!(
                project.toolchains,
                vec![Id::raw("bun"), Id::raw("javascript")]
            );

            let project = build_lang_project("bun-config").await;

            assert_eq!(project.language, LanguageType::JavaScript);
            assert_eq!(
                project.toolchains,
                vec![Id::raw("bun"), Id::raw("javascript")]
            );
        }

        #[tokio::test(flavor = "multi_thread")]
        async fn detects_deno() {
            let project = build_lang_project("deno").await;

            assert_eq!(project.language, LanguageType::JavaScript);
            assert_eq!(
                project.toolchains,
                vec![Id::raw("deno"), Id::raw("javascript")]
            );

            let project = build_lang_project("deno-config").await;

            assert_eq!(project.language, LanguageType::JavaScript);
            assert_eq!(
                project.toolchains,
                vec![Id::raw("deno"), Id::raw("javascript")]
            );
        }

        #[tokio::test(flavor = "multi_thread")]
        async fn detects_go() {
            let project = build_lang_project("go").await;

            assert_eq!(project.language, LanguageType::Go);
            assert_eq!(project.toolchains, vec![Id::raw("go")]);

            let project = build_lang_project("go-config").await;

            assert_eq!(project.language, LanguageType::Go);
            assert_eq!(project.toolchains, vec![Id::raw("go")]);
        }

        #[tokio::test(flavor = "multi_thread")]
        async fn detects_js() {
            let project = build_lang_project("js").await;

            // npm is configured and requires Node.js
            assert_eq!(project.language, LanguageType::JavaScript);
            assert_eq!(
                project.toolchains,
                vec![Id::raw("javascript"), Id::raw("node"), Id::raw("npm")]
            );

            let project = build_lang_project("js-config").await;

            // Bun and Deno both detect `package.json`
            assert_eq!(project.language, LanguageType::JavaScript);
            assert_eq!(
                project.toolchains,
                vec![
                    Id::raw("bun"),
                    Id::raw("deno"),
                    Id::raw("javascript"),
                    Id::raw("node"),
                    Id::raw("npm"),
                ]
            );
        }

        #[tokio::test(flavor = "multi_thread")]
        async fn detects_other() {
            let project = build_lang_project("other").await;

            assert_eq!(project.language, LanguageType::Kotlin);
            assert_eq!(project.toolchains, vec![Id::raw("system")]);
        }

        #[tokio::test(flavor = "multi_thread")]
        async fn detects_php() {
            let project = build_lang_project("php").await;

            assert_eq!(project.language, LanguageType::Php);
            assert_eq!(project.toolchains, vec![Id::raw("system")]);

            let project = build_lang_project("php-config").await;

            // no php toolchain yet
            assert_eq!(project.language, LanguageType::Unknown);
            assert_eq!(project.toolchains, vec![Id::raw("system")]);
        }

        #[tokio::test(flavor = "multi_thread")]
        async fn detects_python() {
            let project = build_lang_project("python").await;

            // pip is configured and requires Python
            assert_eq!(project.language, LanguageType::Python);
            assert_eq!(
                project.toolchains,
                vec![Id::raw("unstable_pip"), Id::raw("unstable_python")]
            );

            let project = build_lang_project("python-config").await;

            assert_eq!(project.language, LanguageType::Python);
            assert_eq!(
                project.toolchains,
                vec![Id::raw("unstable_pip"), Id::raw("unstable_python")]
            );
        }

        #[tokio::test(flavor = "multi_thread")]
        async fn detects_ruby() {
            let project = build_lang_project("ruby").await;

            assert_eq!(project.language, LanguageType::Ruby);
            assert_eq!(project.toolchains, vec![Id::raw("system")]);

            let project = build_lang_project("ruby-config").await;

            // no ruby toolchain yet
            assert_eq!(project.language, LanguageType::Unknown);
            assert_eq!(project.toolchains, vec![Id::raw("system")]);
        }

        #[tokio::test(flavor = "multi_thread")]
        async fn detects_rust() {
            let project = build_lang_project("rust").await;

            assert_eq!(project.language, LanguageType::Rust);
            assert_eq!(project.toolchains, vec![Id::raw("rust")]);

            let project = build_lang_project("rust-config").await;

            assert_eq!(project.language, LanguageType::Rust);
            assert_eq!(project.toolchains, vec![Id::raw("rust")]);
        }

        #[tokio::test(flavor = "multi_thread")]
        async fn detects_ts() {
            let project = build_lang_project("ts").await;

            assert_eq!(project.language, LanguageType::TypeScript);
            assert_eq!(project.toolchains, vec![Id::raw("typescript")]);

            let project = build_lang_project("ts-config").await;

            assert_eq!(project.language, LanguageType::TypeScript);
            assert_eq!(project.toolchains, vec![Id::raw("typescript")]);

            let project = build_lang_project("ts-enabled").await;

            assert_eq!(project.language, LanguageType::Unknown);
            assert_eq!(project.toolchains, vec![Id::raw("typescript")]);

            let project = build_lang_project("ts-disabled").await;

            assert_eq!(project.language, LanguageType::TypeScript);
            assert_eq!(project.toolchains, vec![Id::raw("system")]);
        }
    }

    mod detect_toolchain {
        use super::*;

        #[tokio::test(flavor = "multi_thread")]
        async fn inherits_from_config() {
            let sandbox = create_sandbox("builder");
            let project = build_project_without_inherited("baz", sandbox.path()).await;

            // Bun and Deno both detect `package.json`
            assert_eq!(
                project.toolchains,
                vec![
                    Id::raw("bun"),
                    Id::raw("deno"),
                    Id::raw("javascript"),
                    Id::raw("node"),
                    Id::raw("npm"),
                ]
            );
        }

        #[tokio::test(flavor = "multi_thread")]
        async fn infers_from_config_lang() {
            let sandbox = create_sandbox("builder");
            let project = build_project_without_inherited("bar", sandbox.path()).await;

            assert_eq!(project.toolchains, vec![Id::raw("rust"),]);
        }

        #[tokio::test(flavor = "multi_thread")]
        async fn infers_from_detected_lang() {
            let sandbox = create_sandbox("builder");
            let project = build_project_without_inherited("foo", sandbox.path()).await;

            // Bun and Deno both detect `package.json`
            assert_eq!(
                project.toolchains,
                vec![
                    Id::raw("bun"),
                    Id::raw("deno"),
                    Id::raw("javascript"),
                    Id::raw("node"),
                    Id::raw("npm"),
                ]
            );
        }

        async fn build_test_toolchains_project(config: &str) -> Project {
            let sandbox = create_sandbox("builder");
            sandbox.create_file("reqs/moon.yml", config);

            WorkspaceMocker::new(sandbox.path())
                .with_test_toolchains()
                .build_project("reqs")
                .await
        }

        #[tokio::test(flavor = "multi_thread")]
        async fn adds_requirements_of_configured_toolchains() {
            let project =
                build_test_toolchains_project("toolchains:\n  default: ['tc-tier2-reqs']\n").await;

            assert_eq!(
                project.toolchains,
                vec![Id::raw("tc-tier2-reqs"), Id::raw("tc-tier3")]
            );
        }

        #[tokio::test(flavor = "multi_thread")]
        async fn adds_requirements_transitively_with_the_project_config() {
            let project = build_test_toolchains_project(
                "toolchains:\n  default: ['tc-tier2-setup-env']\n  tc-tier2-setup-env:\n    testRequires: [{ id: 'tc-tier2-reqs' }]\n",
            )
            .await;

            // Sorted when the project is built
            assert_eq!(
                project.toolchains,
                vec![
                    Id::raw("tc-tier2-reqs"),
                    Id::raw("tc-tier2-setup-env"),
                    Id::raw("tc-tier3")
                ]
            );
        }

        // Like a Node.js project also using JavaScript, which requires it
        #[tokio::test(flavor = "multi_thread")]
        async fn adds_toolchains_that_require_configured_toolchains() {
            let project =
                build_test_toolchains_project("toolchains:\n  default: ['tc-tier3']\n").await;

            assert_eq!(
                project.toolchains,
                vec![
                    Id::raw("tc-tier2-reqs"),
                    Id::raw("tc-tier3"),
                    Id::raw("tc-tier3-reqs")
                ]
            );
        }

        #[tokio::test(flavor = "multi_thread")]
        async fn can_disable_toolchains_that_require_configured_toolchains() {
            let project = build_test_toolchains_project(
                "toolchains:\n  default: ['tc-tier3']\n  tc-tier3-reqs: false\n",
            )
            .await;

            assert_eq!(
                project.toolchains,
                vec![Id::raw("tc-tier2-reqs"), Id::raw("tc-tier3")]
            );
        }

        #[tokio::test(flavor = "multi_thread")]
        async fn doesnt_add_toolchains_that_require_disabled_toolchains() {
            let project = build_test_toolchains_project(
                "toolchains:\n  default: ['tc-tier3']\n  tc-tier3: false\n",
            )
            .await;

            assert_eq!(project.toolchains, vec![Id::raw("system")]);
        }

        #[tokio::test(flavor = "multi_thread")]
        async fn can_disable_required_toolchains() {
            let project = build_test_toolchains_project(
                "toolchains:\n  default: ['tc-tier2-reqs']\n  tc-tier3: false\n",
            )
            .await;

            assert_eq!(project.toolchains, vec![Id::raw("tc-tier2-reqs")]);
        }

        #[tokio::test(flavor = "multi_thread")]
        async fn can_disable_toolchains_with_their_unstable_identifier() {
            let project = build_test_toolchains_project(
                "toolchains:\n  default: ['tc-tier2-reqs']\n  unstable_tc-tier3: false\n",
            )
            .await;

            assert_eq!(project.toolchains, vec![Id::raw("tc-tier2-reqs")]);
        }
    }

    mod graph_extending {
        use super::*;

        #[tokio::test(flavor = "multi_thread")]
        async fn inherits_dep() {
            let sandbox = create_sandbox("builder");
            let container = ProjectBuilderContainer::new(sandbox.path());

            let project = container
                .build_project_with("bar", |builder| {
                    builder.extend_with_dependency(ProjectDependencyConfig {
                        id: "foo".try_into().unwrap(),
                        scope: DependencyScope::Development,
                        ..ProjectDependencyConfig::default()
                    });
                })
                .await;

            assert_eq!(
                project.dependencies,
                vec![ProjectDependencyConfig {
                    id: "foo".try_into().unwrap(),
                    scope: DependencyScope::Development,
                    source: DependencySource::Implicit,
                    ..ProjectDependencyConfig::default()
                }]
            );
        }

        #[tokio::test(flavor = "multi_thread")]
        async fn doesnt_override_dep_of_same_id() {
            let sandbox = create_sandbox("builder");
            sandbox.create_file(
                "bar/moon.yml",
                "dependsOn:\n  - id: 'foo'\n    scope: 'development'\n  - 'baz'\n",
            );

            let container = ProjectBuilderContainer::new(sandbox.path());

            let project = container
                .build_project_with("bar", |builder| {
                    builder.extend_with_dependency(ProjectDependencyConfig {
                        id: "foo".try_into().unwrap(),
                        scope: DependencyScope::Production,
                        ..ProjectDependencyConfig::default()
                    });
                    builder.extend_with_dependency(ProjectDependencyConfig {
                        id: "baz".try_into().unwrap(),
                        scope: DependencyScope::Development,
                        ..ProjectDependencyConfig::default()
                    });
                })
                .await;

            let foo = project
                .dependencies
                .iter()
                .find(|dep| dep.id == "foo")
                .unwrap();
            assert_eq!(
                foo,
                &ProjectDependencyConfig {
                    id: "foo".try_into().unwrap(),
                    scope: DependencyScope::Development,
                    source: DependencySource::Explicit,
                    ..ProjectDependencyConfig::default()
                }
            );

            let baz = project
                .dependencies
                .iter()
                .find(|dep| dep.id == "baz")
                .unwrap();
            assert_eq!(
                baz,
                &ProjectDependencyConfig {
                    id: "baz".try_into().unwrap(),
                    scope: DependencyScope::Production,
                    source: DependencySource::Explicit,
                    ..ProjectDependencyConfig::default()
                }
            );
        }

        #[tokio::test(flavor = "multi_thread")]
        async fn skips_a_dependency_on_itself() {
            let sandbox = create_sandbox("builder");
            let container = ProjectBuilderContainer::new(sandbox.path());

            let project = container
                .build_project_with("bar", |builder| {
                    builder.extend_with_dependency(ProjectDependencyConfig {
                        id: "bar".try_into().unwrap(),
                        ..ProjectDependencyConfig::default()
                    });
                })
                .await;

            assert_eq!(project.dependencies, vec![]);
        }

        #[tokio::test(flavor = "multi_thread")]
        async fn skips_a_dependency_on_its_own_alias() {
            let sandbox = create_sandbox("builder");
            let container = ProjectBuilderContainer::new(sandbox.path());

            let project = container
                .build_project_with("bar", |builder| {
                    builder.set_aliases(vec![ProjectAlias {
                        alias: "@scope/bar".into(),
                        plugin: Id::raw("javascript"),
                    }]);
                    builder.extend_with_dependency(ProjectDependencyConfig {
                        id: "@scope/bar".try_into().unwrap(),
                        ..ProjectDependencyConfig::default()
                    });
                    builder.extend_with_dependency(ProjectDependencyConfig {
                        id: "foo".try_into().unwrap(),
                        ..ProjectDependencyConfig::default()
                    });
                })
                .await;

            assert_eq!(
                project.dependencies,
                vec![ProjectDependencyConfig {
                    id: "foo".try_into().unwrap(),
                    source: DependencySource::Implicit,
                    ..ProjectDependencyConfig::default()
                }]
            );
        }

        #[tokio::test(flavor = "multi_thread")]
        async fn skips_a_configured_dependency_on_itself() {
            let sandbox = create_sandbox("builder");
            sandbox.create_file("bar/moon.yml", "dependsOn: ['bar', 'foo']");

            let project = build_project_without_inherited("bar", sandbox.path()).await;

            assert_eq!(
                project.dependencies,
                vec![ProjectDependencyConfig {
                    id: "foo".try_into().unwrap(),
                    source: DependencySource::Explicit,
                    ..ProjectDependencyConfig::default()
                }]
            );
        }

        #[tokio::test(flavor = "multi_thread")]
        async fn inherits_task() {
            let sandbox = create_sandbox("builder");
            let container = ProjectBuilderContainer::new(sandbox.path());

            let project = container
                .build_project_with("bar", |builder| {
                    builder.extend_with_task(
                        Id::raw("task"),
                        TaskConfig {
                            ..TaskConfig::default()
                        },
                    );
                })
                .await;

            assert!(project.tasks.contains_key("task"));
        }

        #[tokio::test(flavor = "multi_thread")]
        async fn doesnt_override_task_of_same_id() {
            let sandbox = create_sandbox("builder");
            let container = ProjectBuilderContainer::new(sandbox.path());

            let project = container
                .build_project_with("baz", |builder| {
                    builder.extend_with_task(
                        Id::raw("baz"),
                        TaskConfig {
                            command: TaskArgs::String("new-command-name".into()),
                            ..TaskConfig::default()
                        },
                    );
                })
                .await;

            assert!(project.tasks.contains_key("baz"));
            assert_eq!(project.tasks.get("baz").unwrap().command, "baz");
        }
    }
}
