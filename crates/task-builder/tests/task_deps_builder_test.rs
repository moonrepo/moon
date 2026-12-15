use moon_common::Id;
use moon_config::*;
use moon_project::Project;
use moon_task::{Target, TargetTaskScope, Task, TaskOptions};
use moon_task_builder::{TaskDepsBuilder, TasksQuerent};
use rustc_hash::FxHashMap;

#[derive(Default)]
struct TestQuerent {
    pub data: FxHashMap<Target, TaskOptions>,
    pub tag_ids: Vec<Id>,
    pub task_tags: FxHashMap<Target, Vec<Id>>,
    pub task_has_outputs: FxHashMap<Target, bool>,
}

impl TasksQuerent for TestQuerent {
    fn query_projects_by_tag(&self, _tag: &str) -> miette::Result<Vec<&Id>> {
        Ok(self.tag_ids.iter().collect())
    }

    fn query_tasks(
        &self,
        project_ids: Vec<&Id>,
        task_scope: (TargetTaskScope, &str),
    ) -> miette::Result<Vec<(&Target, &TaskOptions)>> {
        Ok(self
            .data
            .iter()
            .filter_map(|(target, options)| {
                let other_project_id = target.get_project_id().ok()?;
                let other_task_id = target.get_task_id().ok()?;

                if !project_ids.iter().any(|id| id.as_str() == other_project_id) {
                    return None;
                }

                match task_scope {
                    (TargetTaskScope::Id, task_id) => {
                        if other_task_id == task_id {
                            Some((target, options))
                        } else {
                            None
                        }
                    }
                    (TargetTaskScope::Tag, tag_id) => {
                        if self
                            .task_tags
                            .get(target)
                            .is_some_and(|tags| tags.iter().any(|tag| tag.as_str() == tag_id))
                        {
                            Some((target, options))
                        } else {
                            None
                        }
                    }
                }
            })
            .collect::<Vec<_>>())
    }

    fn query_task_has_outputs(&self, target: &Target) -> bool {
        self.task_has_outputs.get(target).copied().unwrap_or(false)
    }
}

fn create_project() -> Project {
    Project {
        id: Id::raw("project"),
        ..Default::default()
    }
}

fn create_task() -> Task {
    Task {
        id: Id::raw("task"),
        target: Target::new("project", "task").unwrap(),
        ..Task::default()
    }
}

fn dep_ignored(target_str: &str) -> TaskDependencyConfig {
    TaskDependencyConfig {
        target: Target::parse(target_str).unwrap(),
        cache_strategy: Some(TaskDependencyCacheStrategy::Ignored),
        ..Default::default()
    }
}

// A dependency as declared in configuration
fn dep_typed(target_str: &str, type_of: TaskDependencyType) -> TaskDependencyConfig {
    TaskDependencyConfig {
        target: Target::parse(target_str).unwrap(),
        type_of,
        ..Default::default()
    }
}

// A dependency after it has been built/resolved
fn dep_ignored_typed(target_str: &str, type_of: TaskDependencyType) -> TaskDependencyConfig {
    TaskDependencyConfig {
        type_of,
        ..dep_ignored(target_str)
    }
}

fn assert_deps_eq(mut actual: Vec<TaskDependencyConfig>, mut expected: Vec<TaskDependencyConfig>) {
    // Order from FxHashMap iteration is not deterministic
    actual.sort_by(|a, b| a.target.as_str().cmp(b.target.as_str()));
    expected.sort_by(|a, b| a.target.as_str().cmp(b.target.as_str()));
    assert_eq!(actual, expected);
}

fn build_task_deps(project: &mut Project, task: &mut Task) {
    build_task_deps_with_data(project, task, FxHashMap::default());
}

fn build_task_deps_with_data(
    project: &mut Project,
    task: &mut Task,
    data: FxHashMap<Target, TaskOptions>,
) {
    build_task_deps_with_querent(
        project,
        task,
        TestQuerent {
            data,
            tag_ids: vec![],
            task_tags: FxHashMap::default(),
            task_has_outputs: FxHashMap::default(),
        },
    )
}

fn build_task_deps_with_querent(project: &mut Project, task: &mut Task, querent: TestQuerent) {
    TaskDepsBuilder {
        querent: Box::new(querent),
        project: Some(project),
        root_project_id: None,
        task,
    }
    .build()
    .unwrap()
}

// The message of the error, which (unlike a panic) is not wrapped
// to the width of the terminal, so it can be matched in full
fn build_task_deps_error(
    project: &mut Project,
    task: &mut Task,
    data: FxHashMap<Target, TaskOptions>,
) -> String {
    TaskDepsBuilder {
        querent: Box::new(TestQuerent {
            data,
            ..Default::default()
        }),
        project: Some(project),
        root_project_id: None,
        task,
    }
    .build()
    .unwrap_err()
    .to_string()
}

mod task_deps_builder {
    use super::*;

    fn allow_failure_data() -> FxHashMap<Target, TaskOptions> {
        FxHashMap::from_iter([(
            Target::parse("project:allow-failure").unwrap(),
            TaskOptions {
                on_failure: Some(TaskOptionOnFailure::Allow.into()),
                ..Default::default()
            },
        )])
    }

    #[test]
    #[should_panic(expected = "Task project:task cannot depend on task project:allow-failure")]
    fn errors_if_dep_on_allow_failure() {
        let mut project = create_project();

        let mut task = create_task();
        task.deps.push(TaskDependencyConfig::new(
            Target::parse("allow-failure").unwrap(),
        ));

        build_task_deps_with_data(&mut project, &mut task, allow_failure_data());
    }

    #[test]
    #[should_panic(expected = "Task project:task cannot depend on task project:allow-failure")]
    fn errors_if_dep_on_allow_failure_with_exit_codes() {
        let mut project = create_project();

        let mut task = create_task();
        task.deps.push(TaskDependencyConfig::new(
            Target::parse("allow-failure").unwrap(),
        ));

        let mut data = allow_failure_data();

        for options in data.values_mut() {
            options.on_failure = Some(TaskOptionOnFailureEntry::Object(
                TaskOptionOnFailureConfig {
                    exit_codes: vec![2],
                    type_of: TaskOptionOnFailure::Allow,
                },
            ));
        }

        build_task_deps_with_data(&mut project, &mut task, data);
    }

    #[test]
    fn doesnt_error_if_dep_on_allow_failure_and_cleanup() {
        let mut project = create_project();

        let mut task = create_task();
        task.deps
            .push(dep_typed("allow-failure", TaskDependencyType::Cleanup));

        build_task_deps_with_data(&mut project, &mut task, allow_failure_data());

        assert_eq!(
            task.deps,
            vec![dep_ignored_typed(
                "project:allow-failure",
                TaskDependencyType::Cleanup
            )]
        );
    }

    // The task is skipped when a wait dependency fails before it starts,
    // which would silently pass the pipeline if the dependency can fail
    #[test]
    #[should_panic(expected = "Task project:task cannot depend on task project:allow-failure")]
    fn errors_if_dep_on_allow_failure_and_wait() {
        let mut project = create_project();

        let mut task = create_task();
        task.deps
            .push(dep_typed("allow-failure", TaskDependencyType::Wait));

        build_task_deps_with_data(&mut project, &mut task, allow_failure_data());
    }

    // An expected failure passes, so dependents can rely on it
    #[test]
    fn doesnt_error_if_dep_on_expect_failure() {
        for type_of in [TaskDependencyType::Required, TaskDependencyType::Wait] {
            let mut project = create_project();

            let mut task = create_task();
            task.deps.push(dep_typed("expect-failure", type_of));

            build_task_deps_with_data(
                &mut project,
                &mut task,
                FxHashMap::from_iter([(
                    Target::parse("project:expect-failure").unwrap(),
                    TaskOptions {
                        on_failure: Some(TaskOptionOnFailure::Expect.into()),
                        ..Default::default()
                    },
                )]),
            );

            assert_eq!(task.deps.len(), 1);
        }
    }

    mod run_in_ci {
        use super::*;

        fn get_error(type_of: TaskDependencyType, dep_options: TaskOptions) -> String {
            let mut project = create_project();

            let mut task = create_task();
            task.options.run_in_ci = TaskOptionRunInCI::Enabled(true);
            task.deps.push(dep_typed("no-ci", type_of));

            build_task_deps_error(
                &mut project,
                &mut task,
                FxHashMap::from_iter([(Target::parse("project:no-ci").unwrap(), dep_options)]),
            )
        }

        #[test]
        fn errors_with_how_to_resolve() {
            let error = get_error(
                TaskDependencyType::Required,
                TaskOptions {
                    run_in_ci: TaskOptionRunInCI::Enabled(false),
                    ..Default::default()
                },
            );

            for expected in [
                "because options.runInCI is disabled. Because of this",
                "- Enable options.runInCI for the dependency, so that both run in CI.",
                "- Set options.runInCI to skip for the dependency, so that the task runs in CI without it.",
                "- Disable options.runInCI for the task, so that neither runs in CI.",
            ] {
                assert!(error.contains(expected), "{error}");
            }
        }

        // Persistent tasks are disabled by default, so it may not have been configured
        #[test]
        fn errors_with_the_default_of_persistent_deps() {
            let error = get_error(
                TaskDependencyType::Wait,
                TaskOptions {
                    persistent: true,
                    run_in_ci: TaskOptionRunInCI::Enabled(false),
                    ..Default::default()
                },
            );

            assert!(
                error.contains(
                    "because options.runInCI is disabled, which is the default for persistent tasks. Because of this"
                ),
                "{error}"
            );
        }

        #[test]
        #[should_panic(expected = "Task project:task cannot depend on task project:no-ci")]
        fn errors_if_dep_not_enabled() {
            let mut project = create_project();

            let mut task = create_task();
            task.options.run_in_ci = TaskOptionRunInCI::Enabled(true);
            task.deps
                .push(TaskDependencyConfig::new(Target::parse("no-ci").unwrap()));

            build_task_deps_with_data(
                &mut project,
                &mut task,
                FxHashMap::from_iter([(
                    Target::parse("project:no-ci").unwrap(),
                    TaskOptions {
                        run_in_ci: TaskOptionRunInCI::Enabled(false),
                        ..Default::default()
                    },
                )]),
            );
        }

        #[test]
        fn doesnt_error_if_dep_not_enabled_but_cleanup() {
            let mut project = create_project();

            let mut task = create_task();
            task.options.run_in_ci = TaskOptionRunInCI::Enabled(true);
            task.deps
                .push(dep_typed("no-ci", TaskDependencyType::Cleanup));

            build_task_deps_with_data(
                &mut project,
                &mut task,
                FxHashMap::from_iter([(
                    Target::parse("project:no-ci").unwrap(),
                    TaskOptions {
                        run_in_ci: TaskOptionRunInCI::Enabled(false),
                        ..Default::default()
                    },
                )]),
            );

            assert_eq!(
                task.deps,
                vec![dep_ignored_typed(
                    "project:no-ci",
                    TaskDependencyType::Cleanup
                )]
            );
        }

        // The task would run in CI without the dependency it waits on
        #[test]
        #[should_panic(expected = "Task project:task cannot depend on task project:no-ci")]
        fn errors_if_dep_not_enabled_and_wait() {
            let mut project = create_project();

            let mut task = create_task();
            task.options.run_in_ci = TaskOptionRunInCI::Enabled(true);
            task.deps.push(dep_typed("no-ci", TaskDependencyType::Wait));

            build_task_deps_with_data(
                &mut project,
                &mut task,
                FxHashMap::from_iter([(
                    Target::parse("project:no-ci").unwrap(),
                    TaskOptions {
                        run_in_ci: TaskOptionRunInCI::Enabled(false),
                        ..Default::default()
                    },
                )]),
            );
        }

        #[test]
        fn doesnt_errors_if_dep_enabled() {
            let mut project = create_project();

            let mut task = create_task();
            task.options.run_in_ci = TaskOptionRunInCI::Enabled(false);
            task.deps
                .push(TaskDependencyConfig::new(Target::parse("ci").unwrap()));

            build_task_deps_with_data(
                &mut project,
                &mut task,
                FxHashMap::from_iter([(
                    Target::parse("project:ci").unwrap(),
                    TaskOptions {
                        run_in_ci: TaskOptionRunInCI::Enabled(true),
                        ..Default::default()
                    },
                )]),
            );
        }

        #[test]
        fn doesnt_errors_if_dep_is_skipped() {
            let mut project = create_project();

            let mut task = create_task();
            task.options.run_in_ci = TaskOptionRunInCI::Enabled(true);
            task.deps
                .push(TaskDependencyConfig::new(Target::parse("ci").unwrap()));

            build_task_deps_with_data(
                &mut project,
                &mut task,
                FxHashMap::from_iter([(
                    Target::parse("project:ci").unwrap(),
                    TaskOptions {
                        run_in_ci: TaskOptionRunInCI::Skip,
                        ..Default::default()
                    },
                )]),
            );
        }

        #[test]
        fn doesnt_errors_if_task_is_skipped() {
            let mut project = create_project();

            let mut task = create_task();
            task.options.run_in_ci = TaskOptionRunInCI::Skip;
            task.deps
                .push(TaskDependencyConfig::new(Target::parse("ci").unwrap()));

            build_task_deps_with_data(
                &mut project,
                &mut task,
                FxHashMap::from_iter([(
                    Target::parse("project:ci").unwrap(),
                    TaskOptions {
                        run_in_ci: TaskOptionRunInCI::Enabled(true),
                        ..Default::default()
                    },
                )]),
            );
        }

        #[test]
        fn doesnt_errors_if_both_are_skipped() {
            let mut project = create_project();

            let mut task = create_task();
            task.options.run_in_ci = TaskOptionRunInCI::Skip;
            task.deps
                .push(TaskDependencyConfig::new(Target::parse("ci").unwrap()));

            build_task_deps_with_data(
                &mut project,
                &mut task,
                FxHashMap::from_iter([(
                    Target::parse("project:ci").unwrap(),
                    TaskOptions {
                        run_in_ci: TaskOptionRunInCI::Skip,
                        ..Default::default()
                    },
                )]),
            );
        }
    }

    mod interactive {
        use super::*;

        fn interactive_data() -> FxHashMap<Target, TaskOptions> {
            FxHashMap::from_iter([(
                Target::parse("project:interactive").unwrap(),
                TaskOptions {
                    interactive: true,
                    ..Default::default()
                },
            )])
        }

        // An interactive dependency runs in isolation, so nothing can run alongside it
        #[test]
        fn errors_for_interactive_wait_dep() {
            let mut project = create_project();

            let mut task = create_task();
            task.deps
                .push(dep_typed("interactive", TaskDependencyType::Wait));

            let error = build_task_deps_error(&mut project, &mut task, interactive_data());

            assert!(
                error.contains(
                    "Task project:task cannot depend on interactive task project:interactive as a wait dependency"
                ),
                "{error}"
            );
        }

        #[test]
        fn doesnt_error_for_interactive_required_dep() {
            let mut project = create_project();

            let mut task = create_task();
            task.deps
                .push(dep_typed("interactive", TaskDependencyType::Required));

            build_task_deps_with_data(&mut project, &mut task, interactive_data());

            assert_eq!(task.deps, vec![dep_ignored("project:interactive")]);
        }

        #[test]
        fn doesnt_error_for_interactive_cleanup_dep() {
            let mut project = create_project();

            let mut task = create_task();
            task.deps
                .push(dep_typed("interactive", TaskDependencyType::Cleanup));

            build_task_deps_with_data(&mut project, &mut task, interactive_data());

            assert_eq!(
                task.deps,
                vec![dep_ignored_typed(
                    "project:interactive",
                    TaskDependencyType::Cleanup
                )]
            );
        }
    }

    mod persistent {
        use super::*;

        fn persistent_data() -> FxHashMap<Target, TaskOptions> {
            FxHashMap::from_iter([(
                Target::parse("project:persistent").unwrap(),
                TaskOptions {
                    persistent: true,
                    ..Default::default()
                },
            )])
        }

        fn not_persistent_data() -> FxHashMap<Target, TaskOptions> {
            FxHashMap::from_iter([(
                Target::parse("project:not-persistent").unwrap(),
                TaskOptions {
                    persistent: false,
                    ..Default::default()
                },
            )])
        }

        #[test]
        #[should_panic(
            expected = "Non-persistent task project:task cannot depend on persistent task"
        )]
        fn errors_for_invalid_persistent_chain() {
            let mut project = create_project();

            let mut task = create_task();
            task.options.persistent = false;
            task.deps.push(TaskDependencyConfig::new(
                Target::parse("persistent").unwrap(),
            ));

            build_task_deps_with_data(&mut project, &mut task, persistent_data());
        }

        #[test]
        fn suggests_wait_type_for_invalid_persistent_chain() {
            let mut project = create_project();

            let mut task = create_task();
            task.options.persistent = false;
            task.deps
                .push(dep_typed("persistent", TaskDependencyType::Required));

            let error = build_task_deps_error(&mut project, &mut task, persistent_data());

            assert!(
                error.contains("mark the dependency with type: 'wait' instead"),
                "{error}"
            );
        }

        #[test]
        fn doesnt_error_for_persistent_dep_when_waiting() {
            let mut project = create_project();

            let mut task = create_task();
            task.options.persistent = false;
            task.deps
                .push(dep_typed("persistent", TaskDependencyType::Wait));

            build_task_deps_with_data(&mut project, &mut task, persistent_data());

            assert_eq!(
                task.deps,
                vec![dep_ignored_typed(
                    "project:persistent",
                    TaskDependencyType::Wait
                )]
            );
        }

        #[test]
        fn doesnt_error_for_persistent_task_with_persistent_wait_dep() {
            let mut project = create_project();

            let mut task = create_task();
            task.options.persistent = true;
            task.deps
                .push(dep_typed("persistent", TaskDependencyType::Wait));

            build_task_deps_with_data(&mut project, &mut task, persistent_data());

            assert_eq!(
                task.deps,
                vec![dep_ignored_typed(
                    "project:persistent",
                    TaskDependencyType::Wait
                )]
            );
        }

        #[test]
        fn errors_for_persistent_cleanup_dep() {
            let mut project = create_project();

            let mut task = create_task();
            task.options.persistent = false;
            task.deps
                .push(dep_typed("persistent", TaskDependencyType::Cleanup));

            let error = build_task_deps_error(&mut project, &mut task, persistent_data());

            assert!(
                error.contains(
                    "Task project:task cannot depend on persistent task project:persistent as a cleanup dependency"
                ),
                "{error}"
            );
        }

        #[test]
        fn errors_for_cleanup_dep_of_persistent_task() {
            let mut project = create_project();

            let mut task = create_task();
            task.options.persistent = true;
            task.deps
                .push(dep_typed("not-persistent", TaskDependencyType::Cleanup));

            let error = build_task_deps_error(&mut project, &mut task, not_persistent_data());

            assert!(
                error.contains(
                    "Persistent task project:task cannot depend on task project:not-persistent as a cleanup dependency"
                ),
                "{error}"
            );
        }

        #[test]
        fn doesnt_error_for_cleanup_dep_of_non_persistent_task() {
            let mut project = create_project();

            let mut task = create_task();
            task.options.persistent = false;
            task.deps
                .push(dep_typed("not-persistent", TaskDependencyType::Cleanup));

            build_task_deps_with_data(&mut project, &mut task, not_persistent_data());

            assert_eq!(
                task.deps,
                vec![dep_ignored_typed(
                    "project:not-persistent",
                    TaskDependencyType::Cleanup
                )]
            );
        }

        #[test]
        fn doesnt_errors_for_valid_persistent_chain() {
            let mut project = create_project();

            let mut task = create_task();
            task.options.persistent = true;
            task.deps.push(TaskDependencyConfig::new(
                Target::parse("not-persistent").unwrap(),
            ));

            build_task_deps_with_data(
                &mut project,
                &mut task,
                FxHashMap::from_iter([(
                    Target::parse("project:not-persistent").unwrap(),
                    TaskOptions {
                        persistent: false,
                        ..Default::default()
                    },
                )]),
            );
        }
    }

    mod all_scope {
        use super::*;

        #[test]
        #[should_panic(
            expected = "Invalid dependency :build for task project:task. All (:) scope is not"
        )]
        fn errors_for_all_scope() {
            let mut project = create_project();

            let mut task = create_task();
            task.deps
                .push(TaskDependencyConfig::new(Target::parse(":build").unwrap()));

            build_task_deps(&mut project, &mut task);
        }
    }

    mod parent_deps_scope {
        use super::*;

        #[test]
        fn no_depends_on() {
            let mut project = create_project();

            let mut task = create_task();
            task.deps
                .push(TaskDependencyConfig::new(Target::parse("^:build").unwrap()));

            build_task_deps(&mut project, &mut task);

            assert!(task.deps.is_empty());
        }

        #[test]
        fn returns_each_parent_task() {
            let mut project = create_project();
            project.dependencies = vec![
                ProjectDependencyConfig::new(Id::raw("foo")),
                ProjectDependencyConfig::new(Id::raw("bar")),
                ProjectDependencyConfig::new(Id::raw("baz")),
                ProjectDependencyConfig::new(Id::raw("qux")),
            ];

            let mut task = create_task();
            task.deps
                .push(TaskDependencyConfig::new(Target::parse("^:build").unwrap()));

            build_task_deps_with_data(
                &mut project,
                &mut task,
                FxHashMap::from_iter([
                    (Target::parse("foo:build").unwrap(), TaskOptions::default()),
                    (Target::parse("bar:build").unwrap(), TaskOptions::default()),
                    (Target::parse("baz:build").unwrap(), TaskOptions::default()),
                ]),
            );

            assert_deps_eq(
                task.deps.clone(),
                vec![
                    dep_ignored("bar:build"),
                    dep_ignored("baz:build"),
                    dep_ignored("foo:build"),
                ],
            );
        }

        #[test]
        fn returns_each_parent_task_only_if_id_matches() {
            let mut project = create_project();
            project.dependencies = vec![
                ProjectDependencyConfig::new(Id::raw("foo")),
                ProjectDependencyConfig::new(Id::raw("bar")),
                ProjectDependencyConfig::new(Id::raw("baz")),
            ];

            let mut task = create_task();
            task.deps
                .push(TaskDependencyConfig::new(Target::parse("^:build").unwrap()));

            TaskDepsBuilder {
                querent: Box::new(TestQuerent {
                    data: FxHashMap::from_iter([
                        (Target::parse("foo:build").unwrap(), TaskOptions::default()),
                        (Target::parse("bar:test").unwrap(), TaskOptions::default()),
                        (Target::parse("baz:lint").unwrap(), TaskOptions::default()),
                        // Ignored
                        (Target::parse("qux:build").unwrap(), TaskOptions::default()),
                    ]),
                    tag_ids: vec![],
                    task_tags: FxHashMap::default(),
                    task_has_outputs: FxHashMap::default(),
                }),
                project: Some(&mut project),
                root_project_id: None,
                task: &mut task,
            }
            .build()
            .unwrap();

            assert_eq!(task.deps, vec![dep_ignored("foo:build")]);
        }

        #[test]
        fn returns_each_parent_task_by_scope() {
            let mut project = create_project();
            project.dependencies = vec![
                {
                    let mut dep = ProjectDependencyConfig::new(Id::raw("foo"));
                    dep.scope = DependencyScope::Build;
                    dep
                },
                {
                    let mut dep = ProjectDependencyConfig::new(Id::raw("bar"));
                    dep.scope = DependencyScope::Development;
                    dep
                },
                {
                    let mut dep = ProjectDependencyConfig::new(Id::raw("baz"));
                    dep.scope = DependencyScope::Production;
                    dep
                },
                {
                    let mut dep = ProjectDependencyConfig::new(Id::raw("qux"));
                    dep.scope = DependencyScope::Peer;
                    dep
                },
            ];

            let mut task = create_task();
            task.deps.push(TaskDependencyConfig::new(
                Target::parse("^build:build").unwrap(),
            ));

            TaskDepsBuilder {
                querent: Box::new(TestQuerent {
                    data: FxHashMap::from_iter([
                        (Target::parse("foo:build").unwrap(), TaskOptions::default()),
                        (Target::parse("bar:test").unwrap(), TaskOptions::default()),
                        (Target::parse("baz:lint").unwrap(), TaskOptions::default()),
                        (Target::parse("qux:build").unwrap(), TaskOptions::default()),
                    ]),
                    tag_ids: vec![],
                    task_tags: FxHashMap::default(),
                    task_has_outputs: FxHashMap::default(),
                }),
                project: Some(&mut project),
                root_project_id: None,
                task: &mut task,
            }
            .build()
            .unwrap();

            assert_eq!(task.deps, vec![dep_ignored("foo:build")]);
        }

        #[test]
        #[should_panic(
            expected = "Invalid dependency ^:build for task project:task, no matching targets"
        )]
        fn can_error_if_non_optional_and_no_results() {
            let mut project = create_project();
            project.dependencies = vec![
                ProjectDependencyConfig::new(Id::raw("foo")),
                ProjectDependencyConfig::new(Id::raw("bar")),
                ProjectDependencyConfig::new(Id::raw("baz")),
            ];

            let mut task = create_task();
            task.deps
                .push(TaskDependencyConfig::new(Target::parse("^:build").unwrap()).required());

            build_task_deps(&mut project, &mut task);
        }
    }

    mod self_scope {
        use super::*;

        fn create_project_task_data() -> FxHashMap<Target, TaskOptions> {
            FxHashMap::from_iter([
                (
                    Target::parse("project:build").unwrap(),
                    TaskOptions::default(),
                ),
                (
                    Target::parse("project:lint").unwrap(),
                    TaskOptions::default(),
                ),
                (
                    Target::parse("project:test").unwrap(),
                    TaskOptions::default(),
                ),
                // Self
                (
                    Target::parse("project:task").unwrap(),
                    TaskOptions::default(),
                ),
            ])
        }

        #[test]
        fn returns_sibling_task() {
            let mut project = create_project();

            let mut task = create_task();
            task.deps
                .push(TaskDependencyConfig::new(Target::parse("~:build").unwrap()));
            // Without scope
            task.deps
                .push(TaskDependencyConfig::new(Target::parse("lint").unwrap()));

            build_task_deps_with_data(&mut project, &mut task, create_project_task_data());

            assert_eq!(
                task.deps,
                vec![dep_ignored("project:build"), dep_ignored("project:lint")]
            );
        }

        #[test]
        fn ignores_self_cycle() {
            let mut project = create_project();

            let mut task = create_task();
            task.deps
                .push(TaskDependencyConfig::new(Target::parse("~:task").unwrap()));

            build_task_deps_with_data(&mut project, &mut task, create_project_task_data());

            assert_eq!(task.deps, vec![]);
        }

        // Only a required dependency on itself is a harmless cycle
        #[test]
        fn errors_for_self_cleanup() {
            let mut project = create_project();

            let mut task = create_task();
            task.deps
                .push(dep_typed("~:task", TaskDependencyType::Cleanup));

            let error = build_task_deps_error(&mut project, &mut task, create_project_task_data());

            assert!(
                error.contains(
                    "Task project:task cannot depend on itself as a cleanup dependency, as it can't run after itself"
                ),
                "{error}"
            );
        }

        #[test]
        fn errors_for_self_wait() {
            let mut project = create_project();

            let mut task = create_task();
            task.deps
                .push(dep_typed("~:task", TaskDependencyType::Wait));

            let error = build_task_deps_error(&mut project, &mut task, create_project_task_data());

            assert!(
                error.contains(
                    "Task project:task cannot depend on itself as a wait dependency, as it can't run alongside itself"
                ),
                "{error}"
            );
        }

        #[test]
        fn ignores_dupe_ids() {
            let mut project = create_project();

            let mut task = create_task();
            task.deps
                .push(TaskDependencyConfig::new(Target::parse("~:build").unwrap()));
            task.deps
                .push(TaskDependencyConfig::new(Target::parse("build").unwrap()));

            build_task_deps_with_data(&mut project, &mut task, create_project_task_data());

            assert_eq!(task.deps, vec![dep_ignored("project:build")]);
        }

        #[test]
        #[should_panic(
            expected = "Invalid dependency ~:unknown for task project:task, target does not exist"
        )]
        fn errors_if_unknown() {
            let mut project = create_project();

            let mut task = create_task();
            task.deps.push(TaskDependencyConfig::new(
                Target::parse("~:unknown").unwrap(),
            ));

            build_task_deps_with_data(&mut project, &mut task, create_project_task_data());
        }

        #[test]
        fn doesnt_error_if_unknown_but_optional() {
            let mut project = create_project();

            let mut task = create_task();
            task.deps
                .push(TaskDependencyConfig::new(Target::parse("~:unknown").unwrap()).optional());

            build_task_deps_with_data(&mut project, &mut task, create_project_task_data());

            assert!(task.deps.is_empty());
        }
    }

    mod id_scope {
        use super::*;

        fn create_project_task_data() -> FxHashMap<Target, TaskOptions> {
            FxHashMap::from_iter([
                (Target::parse("a:build").unwrap(), TaskOptions::default()),
                (Target::parse("b:lint").unwrap(), TaskOptions::default()),
                (Target::parse("c:test").unwrap(), TaskOptions::default()),
                // Self
                (
                    Target::parse("project:task").unwrap(),
                    TaskOptions::default(),
                ),
            ])
        }

        #[test]
        fn returns_task() {
            let mut project = create_project();

            let mut task = create_task();
            task.deps
                .push(TaskDependencyConfig::new(Target::parse("a:build").unwrap()));
            task.deps
                .push(TaskDependencyConfig::new(Target::parse("c:test").unwrap()));

            build_task_deps_with_data(&mut project, &mut task, create_project_task_data());

            assert_eq!(
                task.deps,
                vec![dep_ignored("a:build"), dep_ignored("c:test")]
            );
        }

        #[test]
        fn ignores_self_cycle() {
            let mut project = create_project();

            let mut task = create_task();
            task.deps.push(TaskDependencyConfig::new(
                Target::parse("project:task").unwrap(),
            ));

            build_task_deps_with_data(&mut project, &mut task, create_project_task_data());

            assert_eq!(task.deps, vec![]);
        }

        #[test]
        fn ignores_dupe_ids() {
            let mut project = create_project();

            let mut task = create_task();
            task.deps
                .push(TaskDependencyConfig::new(Target::parse("a:build").unwrap()));
            task.deps
                .push(TaskDependencyConfig::new(Target::parse("a:build").unwrap()));

            build_task_deps_with_data(&mut project, &mut task, create_project_task_data());

            assert_eq!(task.deps, vec![dep_ignored("a:build")]);
        }

        #[test]
        #[should_panic(
            expected = "Invalid dependency d:unknown for task project:task, target does not exist"
        )]
        fn errors_if_unknown() {
            let mut project = create_project();

            let mut task = create_task();
            task.deps.push(TaskDependencyConfig::new(
                Target::parse("d:unknown").unwrap(),
            ));

            build_task_deps_with_data(&mut project, &mut task, create_project_task_data());
        }

        #[test]
        fn doesnt_error_if_unknown_but_optional() {
            let mut project = create_project();

            let mut task = create_task();
            task.deps
                .push(TaskDependencyConfig::new(Target::parse("d:unknown").unwrap()).optional());

            build_task_deps_with_data(&mut project, &mut task, create_project_task_data());

            assert!(task.deps.is_empty());
        }

        #[test]
        fn injects_implicit_project_deps() {
            let mut project = create_project();

            let mut task = create_task();
            task.deps
                .push(TaskDependencyConfig::new(Target::parse("a:build").unwrap()));
            task.deps
                .push(TaskDependencyConfig::new(Target::parse("c:test").unwrap()));

            build_task_deps_with_data(&mut project, &mut task, create_project_task_data());

            assert_eq!(
                project.dependencies,
                vec![
                    ProjectDependencyConfig {
                        id: Id::raw("a"),
                        scope: DependencyScope::Build,
                        source: DependencySource::Implicit,
                        via: Some("task a:build".into())
                    },
                    ProjectDependencyConfig {
                        id: Id::raw("c"),
                        scope: DependencyScope::Build,
                        source: DependencySource::Implicit,
                        via: Some("task c:test".into())
                    }
                ]
            );
        }
    }

    mod tag_scope {
        use super::*;

        #[test]
        fn no_tags() {
            let mut project = create_project();

            let mut task = create_task();
            task.deps.push(TaskDependencyConfig::new(
                Target::parse("#pkg:build").unwrap(),
            ));

            build_task_deps(&mut project, &mut task);

            assert!(task.deps.is_empty());
        }

        #[test]
        fn returns_each_tag_task() {
            let mut project = create_project();

            let mut task = create_task();
            task.deps.push(TaskDependencyConfig::new(
                Target::parse("#pkg:build").unwrap(),
            ));

            build_task_deps_with_querent(
                &mut project,
                &mut task,
                TestQuerent {
                    data: FxHashMap::from_iter([
                        (Target::parse("foo:build").unwrap(), TaskOptions::default()),
                        (Target::parse("bar:build").unwrap(), TaskOptions::default()),
                        (Target::parse("baz:build").unwrap(), TaskOptions::default()),
                    ]),
                    tag_ids: vec![Id::raw("foo"), Id::raw("baz")],
                    task_tags: FxHashMap::default(),
                    task_has_outputs: FxHashMap::default(),
                },
            );

            assert_deps_eq(
                task.deps.clone(),
                vec![dep_ignored("baz:build"), dep_ignored("foo:build")],
            );
        }

        #[test]
        fn returns_each_tag_task_only_if_id_matches() {
            let mut project = create_project();

            let mut task = create_task();
            task.deps.push(TaskDependencyConfig::new(
                Target::parse("#pkg:build").unwrap(),
            ));

            build_task_deps_with_querent(
                &mut project,
                &mut task,
                TestQuerent {
                    data: FxHashMap::from_iter([
                        (Target::parse("foo:build").unwrap(), TaskOptions::default()),
                        (Target::parse("bar:lint").unwrap(), TaskOptions::default()),
                        (Target::parse("baz:test").unwrap(), TaskOptions::default()),
                    ]),
                    tag_ids: vec![Id::raw("foo"), Id::raw("baz")],
                    task_tags: FxHashMap::default(),
                    task_has_outputs: FxHashMap::default(),
                },
            );

            assert_eq!(task.deps, vec![dep_ignored("foo:build")]);
        }

        #[test]
        #[should_panic(
            expected = "Invalid dependency #pkg:build for task project:task, no matching targets"
        )]
        fn can_error_if_non_optional_and_no_results() {
            let mut project = create_project();

            let mut task = create_task();
            task.deps
                .push(TaskDependencyConfig::new(Target::parse("#pkg:build").unwrap()).required());

            build_task_deps_with_querent(
                &mut project,
                &mut task,
                TestQuerent {
                    data: FxHashMap::from_iter([]),
                    tag_ids: vec![Id::raw("foo"), Id::raw("baz")],
                    task_tags: FxHashMap::default(),
                    task_has_outputs: FxHashMap::default(),
                },
            );
        }

        #[test]
        fn ignores_self_cycle() {
            let mut project = create_project();

            let mut task = create_task();
            task.deps.push(TaskDependencyConfig::new(
                Target::parse("#pkg:task").unwrap(),
            ));

            build_task_deps_with_querent(
                &mut project,
                &mut task,
                TestQuerent {
                    data: FxHashMap::from_iter([(
                        Target::parse("project:task").unwrap(),
                        TaskOptions::default(),
                    )]),
                    tag_ids: vec![Id::raw("project")],
                    task_tags: FxHashMap::default(),
                    task_has_outputs: FxHashMap::default(),
                },
            );

            assert!(task.deps.is_empty());
        }

        #[test]
        fn injects_implicit_project_deps() {
            let mut project = create_project();

            let mut task = create_task();
            task.deps.push(TaskDependencyConfig::new(
                Target::parse("#pkg:build").unwrap(),
            ));

            build_task_deps_with_querent(
                &mut project,
                &mut task,
                TestQuerent {
                    data: FxHashMap::from_iter([
                        (Target::parse("foo:build").unwrap(), TaskOptions::default()),
                        (Target::parse("bar:build").unwrap(), TaskOptions::default()),
                        (Target::parse("baz:build").unwrap(), TaskOptions::default()),
                    ]),
                    tag_ids: vec![Id::raw("foo"), Id::raw("baz")],
                    task_tags: FxHashMap::default(),
                    task_has_outputs: FxHashMap::default(),
                },
            );

            assert_eq!(
                project.dependencies,
                vec![
                    ProjectDependencyConfig {
                        id: Id::raw("baz"),
                        scope: DependencyScope::Build,
                        source: DependencySource::Implicit,
                        via: Some("task baz:build".into())
                    },
                    ProjectDependencyConfig {
                        id: Id::raw("foo"),
                        scope: DependencyScope::Build,
                        source: DependencySource::Implicit,
                        via: Some("task foo:build".into())
                    },
                ]
            );
        }
    }

    mod task_tag_scope {
        use super::*;

        #[test]
        #[should_panic(
            expected = "Invalid dependency a:#lint for task project:task, target does not exist"
        )]
        fn errors_if_no_tagged_tasks_in_project() {
            // For an `id:#tag` dep, a missing match errors (skip_if_missing = false)
            let mut project = create_project();

            let mut task = create_task();
            task.deps
                .push(TaskDependencyConfig::new(Target::parse("a:#lint").unwrap()));

            build_task_deps_with_querent(
                &mut project,
                &mut task,
                TestQuerent {
                    data: FxHashMap::from_iter([(
                        Target::parse("a:build").unwrap(),
                        TaskOptions::default(),
                    )]),
                    tag_ids: vec![],
                    task_tags: FxHashMap::default(),
                    task_has_outputs: FxHashMap::default(),
                },
            );
        }

        #[test]
        fn doesnt_error_if_optional_and_no_matches() {
            let mut project = create_project();

            let mut task = create_task();
            task.deps
                .push(TaskDependencyConfig::new(Target::parse("a:#lint").unwrap()).optional());

            build_task_deps_with_querent(
                &mut project,
                &mut task,
                TestQuerent {
                    data: FxHashMap::from_iter([]),
                    tag_ids: vec![],
                    task_tags: FxHashMap::default(),
                    task_has_outputs: FxHashMap::default(),
                },
            );

            assert!(task.deps.is_empty());
        }

        #[test]
        fn returns_each_tagged_task_in_project() {
            let mut project = create_project();

            let mut task = create_task();
            task.deps
                .push(TaskDependencyConfig::new(Target::parse("a:#lint").unwrap()));

            build_task_deps_with_querent(
                &mut project,
                &mut task,
                TestQuerent {
                    data: FxHashMap::from_iter([
                        (Target::parse("a:eslint").unwrap(), TaskOptions::default()),
                        (
                            Target::parse("a:stylelint").unwrap(),
                            TaskOptions::default(),
                        ),
                        (Target::parse("a:build").unwrap(), TaskOptions::default()),
                    ]),
                    tag_ids: vec![],
                    task_tags: FxHashMap::from_iter([
                        (Target::parse("a:eslint").unwrap(), vec![Id::raw("lint")]),
                        (Target::parse("a:stylelint").unwrap(), vec![Id::raw("lint")]),
                        // build is not tagged
                    ]),
                    task_has_outputs: FxHashMap::default(),
                },
            );

            assert_deps_eq(
                task.deps.clone(),
                vec![dep_ignored("a:eslint"), dep_ignored("a:stylelint")],
            );
        }

        #[test]
        fn excludes_tasks_in_other_projects() {
            let mut project = create_project();

            let mut task = create_task();
            task.deps
                .push(TaskDependencyConfig::new(Target::parse("a:#lint").unwrap()));

            build_task_deps_with_querent(
                &mut project,
                &mut task,
                TestQuerent {
                    data: FxHashMap::from_iter([
                        (Target::parse("a:eslint").unwrap(), TaskOptions::default()),
                        // tagged but in a different project
                        (Target::parse("b:eslint").unwrap(), TaskOptions::default()),
                    ]),
                    tag_ids: vec![],
                    task_tags: FxHashMap::from_iter([
                        (Target::parse("a:eslint").unwrap(), vec![Id::raw("lint")]),
                        (Target::parse("b:eslint").unwrap(), vec![Id::raw("lint")]),
                    ]),
                    task_has_outputs: FxHashMap::default(),
                },
            );

            assert_eq!(task.deps, vec![dep_ignored("a:eslint")]);
        }

        #[test]
        fn returns_tagged_tasks_across_tagged_projects() {
            // `#projtag:#tasktag` — both project tag and task tag scopes
            let mut project = create_project();

            let mut task = create_task();
            task.deps.push(TaskDependencyConfig::new(
                Target::parse("#pkg:#lint").unwrap(),
            ));

            build_task_deps_with_querent(
                &mut project,
                &mut task,
                TestQuerent {
                    data: FxHashMap::from_iter([
                        (Target::parse("foo:eslint").unwrap(), TaskOptions::default()),
                        (Target::parse("bar:eslint").unwrap(), TaskOptions::default()),
                        (Target::parse("baz:eslint").unwrap(), TaskOptions::default()),
                        // not tagged
                        (Target::parse("foo:build").unwrap(), TaskOptions::default()),
                    ]),
                    // pkg-tag includes foo and baz only
                    tag_ids: vec![Id::raw("foo"), Id::raw("baz")],
                    task_tags: FxHashMap::from_iter([
                        (Target::parse("foo:eslint").unwrap(), vec![Id::raw("lint")]),
                        (Target::parse("bar:eslint").unwrap(), vec![Id::raw("lint")]),
                        (Target::parse("baz:eslint").unwrap(), vec![Id::raw("lint")]),
                    ]),
                    task_has_outputs: FxHashMap::default(),
                },
            );

            // bar is excluded by project-tag scope; foo and baz remain
            let mut actual: Vec<_> = task
                .deps
                .iter()
                .map(|d| d.target.as_str().to_owned())
                .collect();
            actual.sort();

            assert_eq!(actual, vec!["baz:eslint", "foo:eslint"]);
        }
    }
}

mod dep_types {
    use super::*;

    fn create_project_task_data() -> FxHashMap<Target, TaskOptions> {
        FxHashMap::from_iter([
            (
                Target::parse("project:build").unwrap(),
                TaskOptions::default(),
            ),
            (
                Target::parse("project:task").unwrap(),
                TaskOptions::default(),
            ),
        ])
    }

    #[test]
    fn preserves_type_through_parent_scope() {
        let mut project = create_project();
        project.dependencies = vec![
            ProjectDependencyConfig::new(Id::raw("foo")),
            ProjectDependencyConfig::new(Id::raw("bar")),
        ];

        let mut task = create_task();
        task.deps
            .push(dep_typed("^:build", TaskDependencyType::Cleanup));

        build_task_deps_with_data(
            &mut project,
            &mut task,
            FxHashMap::from_iter([
                (Target::parse("foo:build").unwrap(), TaskOptions::default()),
                (Target::parse("bar:build").unwrap(), TaskOptions::default()),
            ]),
        );

        assert_deps_eq(
            task.deps.clone(),
            vec![
                dep_ignored_typed("bar:build", TaskDependencyType::Cleanup),
                dep_ignored_typed("foo:build", TaskDependencyType::Cleanup),
            ],
        );
    }

    #[test]
    fn preserves_type_through_tag_scope() {
        let mut project = create_project();

        let mut task = create_task();
        task.deps
            .push(dep_typed("#pkg:build", TaskDependencyType::Wait));

        build_task_deps_with_querent(
            &mut project,
            &mut task,
            TestQuerent {
                data: FxHashMap::from_iter([
                    (Target::parse("foo:build").unwrap(), TaskOptions::default()),
                    (Target::parse("bar:build").unwrap(), TaskOptions::default()),
                    (Target::parse("baz:build").unwrap(), TaskOptions::default()),
                ]),
                tag_ids: vec![Id::raw("foo"), Id::raw("baz")],
                ..Default::default()
            },
        );

        assert_deps_eq(
            task.deps.clone(),
            vec![
                dep_ignored_typed("baz:build", TaskDependencyType::Wait),
                dep_ignored_typed("foo:build", TaskDependencyType::Wait),
            ],
        );
    }

    #[test]
    fn errors_for_conflicting_types() {
        let mut project = create_project();

        let mut task = create_task();
        task.deps
            .push(dep_typed("~:build", TaskDependencyType::Required));
        task.deps
            .push(dep_typed("~:build", TaskDependencyType::Cleanup));

        let error = build_task_deps_error(&mut project, &mut task, create_project_task_data());

        assert!(
            error.contains(
                "Task project:task depends on task project:build with conflicting types, required and cleanup"
            ),
            "{error}"
        );
    }

    #[test]
    fn errors_for_conflicting_types_across_scopes() {
        let mut project = create_project();

        let mut task = create_task();
        task.deps
            .push(dep_typed("~:build", TaskDependencyType::Wait));
        task.deps
            .push(dep_typed("project:build", TaskDependencyType::Required));

        let error = build_task_deps_error(&mut project, &mut task, create_project_task_data());

        assert!(
            error.contains(
                "Task project:task depends on task project:build with conflicting types, wait and required"
            ),
            "{error}"
        );
    }

    #[test]
    fn doesnt_error_for_same_type_with_different_args() {
        let mut project = create_project();

        let mut task = create_task();
        task.deps.push(TaskDependencyConfig {
            args: vec!["--one".into()],
            ..dep_typed("~:build", TaskDependencyType::Cleanup)
        });
        task.deps.push(TaskDependencyConfig {
            args: vec!["--two".into()],
            ..dep_typed("build", TaskDependencyType::Cleanup)
        });

        build_task_deps_with_data(&mut project, &mut task, create_project_task_data());

        assert_eq!(
            task.deps,
            vec![
                TaskDependencyConfig {
                    args: vec!["--one".into()],
                    ..dep_ignored_typed("project:build", TaskDependencyType::Cleanup)
                },
                TaskDependencyConfig {
                    args: vec!["--two".into()],
                    ..dep_ignored_typed("project:build", TaskDependencyType::Cleanup)
                },
            ]
        );
    }

    #[test]
    fn doesnt_error_for_different_cache_strategies() {
        let mut project = create_project();

        let mut task = create_task();
        task.deps.push(TaskDependencyConfig {
            cache_strategy: Some(TaskDependencyCacheStrategy::Hash),
            ..dep_typed("~:build", TaskDependencyType::Required)
        });
        task.deps.push(TaskDependencyConfig {
            cache_strategy: Some(TaskDependencyCacheStrategy::Ignored),
            ..dep_typed("build", TaskDependencyType::Required)
        });

        build_task_deps_with_data(&mut project, &mut task, create_project_task_data());

        assert_eq!(task.deps.len(), 2);
    }

    #[test]
    fn doesnt_error_for_internal_optional_type() {
        let mut project = create_project();

        // Not configurable, but can be created programmatically,
        // in which case it's treated as required
        let mut task = create_task();
        task.deps
            .push(dep_typed("~:build", TaskDependencyType::Optional));
        task.deps
            .push(dep_typed("build", TaskDependencyType::Required));

        build_task_deps_with_data(&mut project, &mut task, create_project_task_data());

        assert_eq!(
            task.deps,
            vec![
                dep_ignored_typed("project:build", TaskDependencyType::Optional),
                dep_ignored_typed("project:build", TaskDependencyType::Required),
            ]
        );
    }
}

mod cache_strategy {
    use super::*;

    fn dep_target() -> Target {
        Target::parse("other:build").unwrap()
    }

    fn dep_with_strategy(strategy: Option<TaskDependencyCacheStrategy>) -> TaskDependencyConfig {
        TaskDependencyConfig {
            target: dep_target(),
            cache_strategy: strategy,
            ..Default::default()
        }
    }

    fn build_with_dep(
        dep_config: TaskDependencyConfig,
        dep_has_outputs: bool,
    ) -> Vec<TaskDependencyConfig> {
        let mut project = create_project();
        let mut task = create_task();
        task.deps = vec![dep_config];

        build_task_deps_with_querent(
            &mut project,
            &mut task,
            TestQuerent {
                data: FxHashMap::from_iter([(dep_target(), TaskOptions::default())]),
                task_has_outputs: FxHashMap::from_iter([(dep_target(), dep_has_outputs)]),
                ..Default::default()
            },
        );

        task.deps
    }

    #[test]
    fn resolves_to_hash_when_dep_has_outputs() {
        let deps = build_with_dep(dep_with_strategy(None), true);
        assert_eq!(
            deps[0].cache_strategy,
            Some(TaskDependencyCacheStrategy::Hash)
        );
    }

    #[test]
    fn resolves_to_ignored_when_dep_has_no_outputs() {
        let deps = build_with_dep(dep_with_strategy(None), false);
        assert_eq!(
            deps[0].cache_strategy,
            Some(TaskDependencyCacheStrategy::Ignored)
        );
    }

    #[test]
    fn explicit_hash_left_unchanged() {
        let deps = build_with_dep(
            dep_with_strategy(Some(TaskDependencyCacheStrategy::Hash)),
            false,
        );
        assert_eq!(
            deps[0].cache_strategy,
            Some(TaskDependencyCacheStrategy::Hash)
        );
    }

    #[test]
    fn explicit_ignored_left_unchanged() {
        let deps = build_with_dep(
            dep_with_strategy(Some(TaskDependencyCacheStrategy::Ignored)),
            true,
        );
        assert_eq!(
            deps[0].cache_strategy,
            Some(TaskDependencyCacheStrategy::Ignored)
        );
    }

    #[test]
    fn explicit_outputs_left_unchanged() {
        let deps = build_with_dep(
            dep_with_strategy(Some(TaskDependencyCacheStrategy::Outputs)),
            false,
        );
        assert_eq!(
            deps[0].cache_strategy,
            Some(TaskDependencyCacheStrategy::Outputs)
        );
    }

    #[test]
    fn resolves_to_ignored_for_cleanup_dep_with_outputs() {
        let deps = build_with_dep(
            TaskDependencyConfig {
                type_of: TaskDependencyType::Cleanup,
                ..dep_with_strategy(None)
            },
            true,
        );
        assert_eq!(
            deps[0].cache_strategy,
            Some(TaskDependencyCacheStrategy::Ignored)
        );
    }

    #[test]
    fn resolves_to_ignored_for_wait_dep_with_outputs() {
        let deps = build_with_dep(
            TaskDependencyConfig {
                type_of: TaskDependencyType::Wait,
                ..dep_with_strategy(None)
            },
            true,
        );
        assert_eq!(
            deps[0].cache_strategy,
            Some(TaskDependencyCacheStrategy::Ignored)
        );
    }

    #[test]
    fn resolves_to_ignored_for_cleanup_dep_without_outputs() {
        let deps = build_with_dep(
            TaskDependencyConfig {
                type_of: TaskDependencyType::Cleanup,
                ..dep_with_strategy(None)
            },
            false,
        );
        assert_eq!(
            deps[0].cache_strategy,
            Some(TaskDependencyCacheStrategy::Ignored)
        );
    }
}
