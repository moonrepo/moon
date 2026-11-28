use moon_config::{LanguageType, LayerType, StackType, TaskType};
use moon_query::{
    ComparisonOperator, Condition, Criteria, Field, FieldValues, LogicalOperator, build_query,
};
use std::borrow::Cow;

fn value_list<I: IntoIterator<Item = V>, V: AsRef<str>>(list: I) -> FieldValues<'static> {
    list.into_iter()
        .map(|s| Cow::Owned(s.as_ref().to_owned()))
        .collect()
}

mod mql_build {
    use super::*;

    #[test]
    #[should_panic(expected = "Encountered an empty query.")]
    fn errors_if_empty() {
        build_query("").unwrap();
    }

    #[test]
    #[should_panic(expected = "Unknown query field key.")]
    fn errors_unknown_field() {
        build_query("key=value").unwrap();
    }

    #[test]
    fn handles_and() {
        assert_eq!(
            build_query("language=javascript AND language!=typescript").unwrap(),
            Criteria {
                op: LogicalOperator::And,
                conditions: vec![
                    Condition::Field {
                        field: Field::Language(vec![LanguageType::JavaScript]),
                        op: ComparisonOperator::Equal,
                    },
                    Condition::Field {
                        field: Field::Language(vec![LanguageType::TypeScript]),
                        op: ComparisonOperator::NotEqual,
                    }
                ],
                input: Some("language=javascript AND language!=typescript".into())
            },
        );
    }

    #[test]
    fn handles_or() {
        assert_eq!(
            build_query("language=javascript || language!=typescript").unwrap(),
            Criteria {
                op: LogicalOperator::Or,
                conditions: vec![
                    Condition::Field {
                        field: Field::Language(vec![LanguageType::JavaScript]),
                        op: ComparisonOperator::Equal,
                    },
                    Condition::Field {
                        field: Field::Language(vec![LanguageType::TypeScript]),
                        op: ComparisonOperator::NotEqual,
                    }
                ],
                input: Some("language=javascript || language!=typescript".into())
            }
        );
    }

    #[test]
    #[should_panic(expected = "Cannot use both AND (&&) and OR (||) logical operators")]
    fn errors_when_mixing_ops() {
        build_query("language=javascript || language!=typescript && language=ruby").unwrap();
    }

    mod nested {
        use super::*;

        #[test]
        fn depth_1() {
            assert_eq!(
                build_query("language=javascript AND (task=foo || task!=bar OR task~baz)").unwrap(),
                Criteria {
                    op: LogicalOperator::And,
                    conditions: vec![
                        Condition::Field {
                            field: Field::Language(vec![LanguageType::JavaScript]),
                            op: ComparisonOperator::Equal,
                        },
                        Condition::Criteria {
                            criteria: Criteria {
                                op: LogicalOperator::Or,
                                conditions: vec![
                                    Condition::Field {
                                        field: Field::Task(value_list(["foo"])),
                                        op: ComparisonOperator::Equal,
                                    },
                                    Condition::Field {
                                        field: Field::Task(value_list(["bar"])),
                                        op: ComparisonOperator::NotEqual,
                                    },
                                    Condition::Field {
                                        field: Field::Task(value_list(["baz"])),
                                        op: ComparisonOperator::Like,
                                    }
                                ],
                                input: None,
                            }
                        }
                    ],
                    input: Some(
                        "language=javascript AND (task=foo || task!=bar OR task~baz)".into()
                    )
                }
            );
        }

        #[test]
        fn depth_1_siblings() {
            assert_eq!(
                build_query("language=javascript AND (task=foo || task!=bar) && (taskType=build AND taskType=run)").unwrap(),
                Criteria {
                    op: LogicalOperator::And,
                    conditions: vec![Condition::Field {
                        field: Field::Language(vec![LanguageType::JavaScript]),
                        op: ComparisonOperator::Equal,
                    }, Condition::Criteria { criteria: Criteria {
                        op: LogicalOperator::Or,
                        conditions: vec![
                            Condition::Field {
                                field: Field::Task(value_list(["foo"])),
                                op: ComparisonOperator::Equal,
                            },
                            Condition::Field {
                                field: Field::Task(value_list(["bar"])),
                                op: ComparisonOperator::NotEqual,
                            },
                        ],
                        input: None,
                    } }, Condition::Criteria { criteria: Criteria {
                        op: LogicalOperator::And,
                        conditions: vec![
                            Condition::Field {
                                field: Field::TaskType(vec![TaskType::Build]),
                                op: ComparisonOperator::Equal,
                            },
                            Condition::Field {
                                field: Field::TaskType(vec![TaskType::Run]),
                                op: ComparisonOperator::Equal,
                            },
                        ],
                        input: None
                    } }],
                    input: Some("language=javascript AND (task=foo || task!=bar) && (taskType=build AND taskType=run)".into())
                }
            );
        }

        #[test]
        fn depth_2() {
            assert_eq!(
                build_query(
                    "language=javascript AND (task=foo || (taskType=build AND taskType=run))"
                )
                .unwrap(),
                Criteria {
                    op: LogicalOperator::And,
                    conditions: vec![
                        Condition::Field {
                            field: Field::Language(vec![LanguageType::JavaScript]),
                            op: ComparisonOperator::Equal,
                        },
                        Condition::Criteria {
                            criteria: Criteria {
                                op: LogicalOperator::Or,
                                conditions: vec![
                                    Condition::Field {
                                        field: Field::Task(value_list(["foo"])),
                                        op: ComparisonOperator::Equal,
                                    },
                                    Condition::Criteria {
                                        criteria: Criteria {
                                            op: LogicalOperator::And,
                                            conditions: vec![
                                                Condition::Field {
                                                    field: Field::TaskType(vec![TaskType::Build]),
                                                    op: ComparisonOperator::Equal,
                                                },
                                                Condition::Field {
                                                    field: Field::TaskType(vec![TaskType::Run]),
                                                    op: ComparisonOperator::Equal,
                                                },
                                            ],
                                            input: None,
                                        }
                                    }
                                ],
                                input: None,
                            }
                        }
                    ],
                    input: Some(
                        "language=javascript AND (task=foo || (taskType=build AND taskType=run))"
                            .into()
                    )
                }
            );
        }

        // #[test]
        // fn depth_2_siblings() {
        //     assert_eq!(
        //         build("language=javascript && ((taskType=test && task~lint*) || (taskType=build && task~build*))")
        //             .unwrap(),
        //         QueryCriteria {
        //             op: Some(LogicalOperator::And),
        //             fields: vec![QueryField {
        //                 field: Field::Language(vec![LanguageType::JavaScript]),
        //                 op: ComparisonOperator::Equal,
        //             },],
        //             criteria: vec![QueryCriteria {
        //                 op: Some(LogicalOperator::Or),
        //                 fields: vec![],
        //                 criteria: vec![QueryCriteria {
        //                     op: Some(LogicalOperator::And),
        //                     fields: vec![
        //                         QueryField {
        //                             field: Field::TaskType(vec![TaskType::Test]),
        //                             op: ComparisonOperator::Equal,
        //                         },
        //                         QueryField {
        //                             field: Field::Task(value_list(["lint*"]),
        //                             op: ComparisonOperator::Like,
        //                         },
        //                     ],
        //                     criteria: vec![],
        //                 }, QueryCriteria {
        //                     op: Some(LogicalOperator::And),
        //                     fields: vec![
        //                         QueryField {
        //                             field: Field::TaskType(vec![TaskType::Build]),
        //                             op: ComparisonOperator::Equal,
        //                         },
        //                         QueryField {
        //                             field: Field::Task(value_list(["build*"]),
        //                             op: ComparisonOperator::Like,
        //                         },
        //                     ],
        //                     criteria: vec![],
        //                 }],
        //             }],
        //         }
        //     );
        // }
    }

    mod language {
        use super::*;

        #[test]
        fn valid_value() {
            assert_eq!(
                build_query("language=javascript").unwrap(),
                Criteria {
                    op: LogicalOperator::And,
                    conditions: vec![Condition::Field {
                        field: Field::Language(vec![LanguageType::JavaScript]),
                        op: ComparisonOperator::Equal,
                    }],
                    input: Some("language=javascript".into())
                }
            );
        }

        #[test]
        fn other_value() {
            assert_eq!(
                build_query("language!=other").unwrap(),
                Criteria {
                    op: LogicalOperator::And,
                    conditions: vec![Condition::Field {
                        field: Field::Language(vec![LanguageType::other("other").unwrap()]),
                        op: ComparisonOperator::NotEqual,
                    }],
                    input: Some("language!=other".into())
                }
            );
        }

        #[test]
        #[should_panic(
            expected = "Like operators (~ and !~) are not supported for field language."
        )]
        fn errors_for_like() {
            build_query("language~javascript").unwrap();
        }

        #[test]
        #[should_panic(
            expected = "Like operators (~ and !~) are not supported for field language."
        )]
        fn errors_for_not_like() {
            build_query("language!~javascript").unwrap();
        }
    }

    mod project {
        use super::*;

        #[test]
        fn name_eq() {
            assert_eq!(
                build_query("project!=foo").unwrap(),
                Criteria {
                    op: LogicalOperator::And,
                    conditions: vec![Condition::Field {
                        field: Field::Project(value_list(["foo"])),
                        op: ComparisonOperator::NotEqual,
                    }],
                    input: Some("project!=foo".into())
                }
            );
        }

        #[test]
        fn name_like() {
            assert_eq!(
                build_query("project~foo*").unwrap(),
                Criteria {
                    op: LogicalOperator::And,
                    conditions: vec![Condition::Field {
                        field: Field::Project(value_list(["foo*"])),
                        op: ComparisonOperator::Like,
                    }],
                    input: Some("project~foo*".into())
                }
            );
        }
    }

    mod project_alias {
        use super::*;

        #[test]
        fn alias_eq() {
            assert_eq!(
                build_query("projectAlias=foo").unwrap(),
                Criteria {
                    op: LogicalOperator::And,
                    conditions: vec![Condition::Field {
                        field: Field::ProjectAlias(value_list(["foo"])),
                        op: ComparisonOperator::Equal,
                    }],
                    input: Some("projectAlias=foo".into())
                }
            );
        }

        #[test]
        fn alias_like() {
            assert_eq!(
                build_query("projectAlias!~foo*").unwrap(),
                Criteria {
                    op: LogicalOperator::And,
                    conditions: vec![Condition::Field {
                        field: Field::ProjectAlias(value_list(["foo*"])),
                        op: ComparisonOperator::NotLike,
                    }],
                    input: Some("projectAlias!~foo*".into())
                }
            );
        }

        #[test]
        fn alias_like_scope() {
            assert_eq!(
                build_query("projectAlias~@scope/*").unwrap(),
                Criteria {
                    op: LogicalOperator::And,
                    conditions: vec![Condition::Field {
                        field: Field::ProjectAlias(value_list(["@scope/*"])),
                        op: ComparisonOperator::Like,
                    }],
                    input: Some("projectAlias~@scope/*".into())
                }
            );
        }
    }

    mod project_source {
        use super::*;

        #[test]
        fn source_eq() {
            assert_eq!(
                build_query("projectSource!=packages/foo").unwrap(),
                Criteria {
                    op: LogicalOperator::And,
                    conditions: vec![Condition::Field {
                        field: Field::ProjectSource(value_list(["packages/foo"])),
                        op: ComparisonOperator::NotEqual,
                    }],
                    input: Some("projectSource!=packages/foo".into())
                }
            );
        }

        #[test]
        fn source_like() {
            assert_eq!(
                build_query("projectSource!~packages/*").unwrap(),
                Criteria {
                    op: LogicalOperator::And,
                    conditions: vec![Condition::Field {
                        field: Field::ProjectSource(value_list(["packages/*"])),
                        op: ComparisonOperator::NotLike,
                    }],
                    input: Some("projectSource!~packages/*".into())
                }
            );
        }
    }

    mod project_layer {
        use super::*;

        #[test]
        fn valid_value() {
            assert_eq!(
                build_query("projectLayer=library").unwrap(),
                Criteria {
                    op: LogicalOperator::And,
                    conditions: vec![Condition::Field {
                        field: Field::ProjectLayer(vec![LayerType::Library]),
                        op: ComparisonOperator::Equal,
                    }],
                    input: Some("projectLayer=library".into())
                }
            );
        }

        #[test]
        fn valid_value_list() {
            assert_eq!(
                build_query("projectLayer!=[tool, library]").unwrap(),
                Criteria {
                    op: LogicalOperator::And,
                    conditions: vec![Condition::Field {
                        field: Field::ProjectLayer(vec![LayerType::Tool, LayerType::Library]),
                        op: ComparisonOperator::NotEqual,
                    }],
                    input: Some("projectLayer!=[tool, library]".into())
                }
            );
        }

        #[test]
        #[should_panic(expected = "Unknown query value app for field projectLayer.")]
        fn invalid_value() {
            build_query("projectLayer=app").unwrap();
        }

        #[test]
        #[should_panic(
            expected = "Like operators (~ and !~) are not supported for field projectLayer."
        )]
        fn errors_for_like() {
            build_query("projectLayer~library").unwrap();
        }

        #[test]
        #[should_panic(
            expected = "Like operators (~ and !~) are not supported for field projectLayer."
        )]
        fn errors_for_not_like() {
            build_query("projectLayer!~tool").unwrap();
        }
    }

    mod project_stack {
        use super::*;

        #[test]
        fn valid_value() {
            assert_eq!(
                build_query("projectStack=frontend").unwrap(),
                Criteria {
                    op: LogicalOperator::And,
                    conditions: vec![Condition::Field {
                        field: Field::ProjectStack(vec![StackType::Frontend]),
                        op: ComparisonOperator::Equal,
                    }],
                    input: Some("projectStack=frontend".into())
                }
            );
        }

        #[test]
        fn valid_value_list() {
            assert_eq!(
                build_query("projectStack!=[frontend, backend]").unwrap(),
                Criteria {
                    op: LogicalOperator::And,
                    conditions: vec![Condition::Field {
                        field: Field::ProjectStack(vec![StackType::Frontend, StackType::Backend]),
                        op: ComparisonOperator::NotEqual,
                    }],
                    input: Some("projectStack!=[frontend, backend]".into())
                }
            );
        }

        #[test]
        #[should_panic(expected = "Unknown query value midend for field projectStack.")]
        fn invalid_value() {
            build_query("projectStack=midend").unwrap();
        }

        #[test]
        #[should_panic(
            expected = "Like operators (~ and !~) are not supported for field projectStack."
        )]
        fn errors_for_like() {
            build_query("projectStack~systems").unwrap();
        }

        #[test]
        #[should_panic(
            expected = "Like operators (~ and !~) are not supported for field projectStack."
        )]
        fn errors_for_not_like() {
            build_query("projectStack!~systems").unwrap();
        }
    }

    mod project_tag {
        use super::*;

        #[test]
        fn tag_eq() {
            assert_eq!(
                build_query("projectTag=lib").unwrap(),
                Criteria {
                    op: LogicalOperator::And,
                    conditions: vec![Condition::Field {
                        field: Field::ProjectTag(value_list(["lib"])),
                        op: ComparisonOperator::Equal,
                    }],
                    input: Some("projectTag=lib".into())
                }
            );
        }

        #[test]
        fn tag_neq_list() {
            assert_eq!(
                build_query("projectTag!=[foo,bar]").unwrap(),
                Criteria {
                    op: LogicalOperator::And,
                    conditions: vec![Condition::Field {
                        field: Field::ProjectTag(value_list(["foo", "bar"])),
                        op: ComparisonOperator::NotEqual,
                    }],
                    input: Some("projectTag!=[foo,bar]".into())
                }
            );
        }

        #[test]
        fn tag_like() {
            assert_eq!(
                build_query("projectTag~app-*").unwrap(),
                Criteria {
                    op: LogicalOperator::And,
                    conditions: vec![Condition::Field {
                        field: Field::ProjectTag(value_list(["app-*"])),
                        op: ComparisonOperator::Like,
                    }],
                    input: Some("projectTag~app-*".into())
                }
            );
        }
    }

    mod task {
        use super::*;

        #[test]
        fn task_eq() {
            assert_eq!(
                build_query("task!=foo").unwrap(),
                Criteria {
                    op: LogicalOperator::And,
                    conditions: vec![Condition::Field {
                        field: Field::Task(value_list(["foo"])),
                        op: ComparisonOperator::NotEqual,
                    }],
                    input: Some("task!=foo".into())
                }
            );
        }

        #[test]
        fn task_like() {
            assert_eq!(
                build_query("task~foo*").unwrap(),
                Criteria {
                    op: LogicalOperator::And,
                    conditions: vec![Condition::Field {
                        field: Field::Task(value_list(["foo*"])),
                        op: ComparisonOperator::Like,
                    }],
                    input: Some("task~foo*".into())
                }
            );
        }
    }

    mod task_tag {
        use super::*;

        #[test]
        fn tag_eq() {
            assert_eq!(
                build_query("taskTag=lib").unwrap(),
                Criteria {
                    op: LogicalOperator::And,
                    conditions: vec![Condition::Field {
                        field: Field::TaskTag(value_list(["lib"])),
                        op: ComparisonOperator::Equal,
                    }],
                    input: Some("taskTag=lib".into())
                }
            );
        }

        #[test]
        fn tag_neq_list() {
            assert_eq!(
                build_query("taskTag!=[foo,bar]").unwrap(),
                Criteria {
                    op: LogicalOperator::And,
                    conditions: vec![Condition::Field {
                        field: Field::TaskTag(value_list(["foo", "bar"])),
                        op: ComparisonOperator::NotEqual,
                    }],
                    input: Some("taskTag!=[foo,bar]".into())
                }
            );
        }

        #[test]
        fn tag_like() {
            assert_eq!(
                build_query("taskTag~app-*").unwrap(),
                Criteria {
                    op: LogicalOperator::And,
                    conditions: vec![Condition::Field {
                        field: Field::TaskTag(value_list(["app-*"])),
                        op: ComparisonOperator::Like,
                    }],
                    input: Some("taskTag~app-*".into())
                }
            );
        }
    }

    mod task_toolchain {
        use super::*;

        #[test]
        fn valid_value() {
            assert_eq!(
                build_query("taskToolchain=node").unwrap(),
                Criteria {
                    op: LogicalOperator::And,
                    conditions: vec![Condition::Field {
                        field: Field::TaskToolchain(value_list(["node"])),
                        op: ComparisonOperator::Equal,
                    }],
                    input: Some("taskToolchain=node".into())
                }
            );
        }

        #[test]
        fn valid_value_list() {
            assert_eq!(
                build_query("taskToolchain!=[node, system]").unwrap(),
                Criteria {
                    op: LogicalOperator::And,
                    conditions: vec![Condition::Field {
                        field: Field::TaskToolchain(value_list(["node", "system"])),
                        op: ComparisonOperator::NotEqual,
                    }],
                    input: Some("taskToolchain!=[node, system]".into())
                }
            );
        }
    }

    mod task_type {
        use super::*;

        #[test]
        fn valid_value() {
            assert_eq!(
                build_query("taskType=build").unwrap(),
                Criteria {
                    op: LogicalOperator::And,
                    conditions: vec![Condition::Field {
                        field: Field::TaskType(vec![TaskType::Build]),
                        op: ComparisonOperator::Equal,
                    }],
                    input: Some("taskType=build".into())
                }
            );
        }

        #[test]
        #[should_panic(expected = "Unknown query value kotlin for field taskType.")]
        fn invalid_value() {
            build_query("taskType=kotlin").unwrap();
        }

        #[test]
        #[should_panic(
            expected = "Like operators (~ and !~) are not supported for field taskType."
        )]
        fn errors_for_like() {
            build_query("taskType~node").unwrap();
        }

        #[test]
        #[should_panic(
            expected = "Like operators (~ and !~) are not supported for field taskType."
        )]
        fn errors_for_not_like() {
            build_query("taskType!~node").unwrap();
        }
    }
}

mod matches_list {
    use super::*;

    fn condition(op: ComparisonOperator, values: &[&str]) -> Condition<'static> {
        Condition::Field {
            field: Field::TaskTag(value_list(values)),
            op,
        }
    }

    fn matches(op: ComparisonOperator, query: &[&str], tags: &[&str]) -> bool {
        let cond = condition(op, query);

        let Condition::Field {
            field: Field::TaskTag(values),
            ..
        } = &cond
        else {
            unreachable!();
        };

        cond.matches_list(values, tags).unwrap()
    }

    #[test]
    fn equal_matches_when_any_tag_matches() {
        assert!(matches(
            ComparisonOperator::Equal,
            &["gpu"],
            &["gpu", "docker"]
        ));
        assert!(!matches(ComparisonOperator::Equal, &["gpu"], &["docker"]));
        assert!(!matches(ComparisonOperator::Equal, &["gpu"], &[]));
    }

    #[test]
    fn not_equal_excludes_when_any_tag_matches() {
        assert!(!matches(
            ComparisonOperator::NotEqual,
            &["gpu"],
            &["gpu", "docker"]
        ));
        assert!(matches(ComparisonOperator::NotEqual, &["gpu"], &["docker"]));
        assert!(matches(ComparisonOperator::NotEqual, &["gpu"], &[]));
    }

    #[test]
    fn like_matches_when_any_tag_matches() {
        assert!(matches(
            ComparisonOperator::Like,
            &["runner-*"],
            &["runner-gpu", "docker"]
        ));
        assert!(!matches(
            ComparisonOperator::Like,
            &["runner-*"],
            &["docker"]
        ));
        assert!(!matches(ComparisonOperator::Like, &["runner-*"], &[]));
    }

    #[test]
    fn not_like_excludes_when_any_tag_matches() {
        assert!(!matches(
            ComparisonOperator::NotLike,
            &["runner-*"],
            &["runner-gpu", "docker"]
        ));
        assert!(matches(
            ComparisonOperator::NotLike,
            &["runner-*"],
            &["docker"]
        ));
        assert!(matches(ComparisonOperator::NotLike, &["runner-*"], &[]));
    }
}

mod matches_like {
    use super::*;

    fn condition(op: ComparisonOperator, values: &[&str]) -> Condition<'static> {
        Condition::Field {
            field: Field::Project(value_list(values)),
            op,
        }
    }

    fn matches_id(op: ComparisonOperator, patterns: &[&str], id: &str) -> bool {
        let cond = condition(op, patterns);

        let Condition::Field {
            field: Field::Project(values),
            ..
        } = &cond
        else {
            unreachable!();
        };

        cond.matches(values, id).unwrap()
    }

    fn matches_path(op: ComparisonOperator, patterns: &[&str], path: &str) -> bool {
        let cond = condition(op, patterns);

        let Condition::Field {
            field: Field::Project(values),
            ..
        } = &cond
        else {
            unreachable!();
        };

        cond.matches_path(values, path).unwrap()
    }

    #[test]
    fn star_matches_across_the_scope_of_an_id() {
        assert!(matches_id(ComparisonOperator::Like, &["*"], "@acme/core"));
        assert!(matches_id(ComparisonOperator::Like, &["*"], "app"));
        assert!(matches_id(
            ComparisonOperator::Like,
            &["*core*"],
            "@acme/core"
        ));
        assert!(!matches_id(
            ComparisonOperator::Like,
            &["*core*"],
            "@acme/utils"
        ));
        assert!(matches_id(
            ComparisonOperator::Like,
            &["*/core"],
            "@acme/core"
        ));
        assert!(matches_id(
            ComparisonOperator::Like,
            &["scope/*"],
            "scope/a/b"
        ));
    }

    #[test]
    fn bare_wildcard_matches_every_id() {
        assert!(matches_id(ComparisonOperator::Like, &["*"], "@acme/a/b"));
        assert!(matches_id(ComparisonOperator::Like, &["**"], "@acme/core"));
        assert!(!matches_id(
            ComparisonOperator::NotLike,
            &["*"],
            "@acme/core"
        ));
        assert!(!matches_id(ComparisonOperator::NotLike, &["*"], "app"));
    }

    #[test]
    fn tree_wildcard_matches_zero_components() {
        assert!(matches_id(ComparisonOperator::Like, &["**/core"], "core"));
        assert!(matches_id(
            ComparisonOperator::Like,
            &["**/core"],
            "@acme/core"
        ));
        assert!(matches_id(
            ComparisonOperator::Like,
            &["**/core"],
            "a/b/core"
        ));
        assert!(!matches_id(ComparisonOperator::Like, &["**/core"], "xcore"));
        assert!(matches_id(
            ComparisonOperator::Like,
            &["scope/**/core"],
            "scope/core"
        ));
        assert!(matches_id(
            ComparisonOperator::Like,
            &["scope/**/core"],
            "scope/a/core"
        ));
        assert!(matches_id(
            ComparisonOperator::Like,
            &["scope/**/core"],
            "scope/a/b/core"
        ));
        assert!(!matches_id(
            ComparisonOperator::NotLike,
            &["**/core"],
            "core"
        ));
        assert!(!matches_id(
            ComparisonOperator::NotLike,
            &["scope/**/core"],
            "scope/core"
        ));
    }

    #[test]
    fn class_with_a_slash_keeps_its_range() {
        assert!(matches_id(
            ComparisonOperator::Like,
            &["pkg[/-0]core"],
            "pkg0core"
        ));
        assert!(!matches_id(
            ComparisonOperator::Like,
            &["pkg[/-0]core"],
            "pkg.core"
        ));
        assert!(!matches_id(
            ComparisonOperator::Like,
            &["pkg[/-0]core"],
            "pkg-core"
        ));
        assert!(matches_id(
            ComparisonOperator::NotLike,
            &["pkg[/-0]core"],
            "pkg.core"
        ));
    }

    #[test]
    fn question_mark_matches_a_slash_in_an_id() {
        assert!(matches_id(
            ComparisonOperator::Like,
            &["@acme?core"],
            "@acme/core"
        ));
        assert!(!matches_id(
            ComparisonOperator::Like,
            &["@acme?core"],
            "@acme//core"
        ));
    }

    #[test]
    fn not_like_excludes_a_scoped_id() {
        assert!(!matches_id(
            ComparisonOperator::NotLike,
            &["*utils"],
            "@acme/utils"
        ));
        assert!(matches_id(
            ComparisonOperator::NotLike,
            &["*utils"],
            "@acme/core"
        ));
        assert!(matches_id(ComparisonOperator::NotLike, &["*utils"], "app"));
    }

    #[test]
    fn keeps_the_rest_of_the_glob_syntax_for_ids() {
        assert!(matches_id(
            ComparisonOperator::Like,
            &["@acme/*"],
            "@acme/core"
        ));
        assert!(!matches_id(ComparisonOperator::Like, &["@acme/*"], "app"));
        assert!(matches_id(ComparisonOperator::Like, &["{b,d}"], "d"));
        assert!(!matches_id(ComparisonOperator::Like, &["{b,d}"], "c"));
        assert!(matches_id(ComparisonOperator::Like, &["[ab]-?"], "b-1"));
        assert!(matches_id(
            ComparisonOperator::Like,
            &["@acme/**"],
            "@acme/core"
        ));
    }

    #[test]
    fn star_doesnt_match_across_a_path_separator() {
        assert!(!matches_path(
            ComparisonOperator::Like,
            &["*"],
            "packages/core"
        ));
        assert!(matches_path(
            ComparisonOperator::Like,
            &["packages/*"],
            "packages/core"
        ));
        assert!(matches_path(
            ComparisonOperator::NotLike,
            &["*"],
            "packages/core"
        ));
    }
}
