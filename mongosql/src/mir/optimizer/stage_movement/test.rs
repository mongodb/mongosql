use crate::{
    catalog::Catalog,
    map,
    mir::{DocumentExpr, SubqueryComparisonOp, SubqueryModifier},
    schema::{self, Schema},
    set,
    util::mir_project_collection,
};
use lazy_static::lazy_static;

lazy_static! {
    static ref CATALOG: Catalog = Catalog::new(map! {
        ("foo", "bar").into() => Schema::Document(
            schema::Document {
                keys:
                    map! {
                        "date0".to_string() => schema::Schema::Atomic(schema::Atomic::Date),
                        "x".to_string() => schema::Schema::Document(
                            schema::Document {
                                keys: map! {
                                    "a".to_string() => schema::Schema::Document(
                                        schema::Document {
                                            keys: map! {
                                                "b".to_string() => schema::Schema::Atomic(schema::Atomic::Double),
                                                "c".to_string() => schema::Schema::Atomic(schema::Atomic::Double),
                                            },
                                            required: set!{"b".to_string(), "c".to_string()},
                                            additional_properties: false,
                                            ..Default::default()
                                            }
                                    )
                                },
                                required: set!{"a".to_string()},
                                additional_properties: false,
                                ..Default::default()
                                }
                        ),
                        "y".to_string() => schema::Schema::Atomic(schema::Atomic::Integer),
                        "z".to_string() => schema::Schema::Atomic(schema::Atomic::Integer),
                    },
                required: set!{"x".to_string()},
                additional_properties: false,
                ..Default::default()
            }
        ),
        ("foo", "bar2").into() => Schema::Document(
            schema::Document {
                keys:
                    map! {
                        "date0".to_string() => schema::Schema::Atomic(schema::Atomic::Date),
                        "x".to_string() => schema::Schema::Document(
                            schema::Document {
                                keys: map! {
                                    "a".to_string() => schema::Schema::Document(
                                        schema::Document {
                                            keys: map! {
                                                "b".to_string() => schema::Schema::Atomic(schema::Atomic::Double),
                                                "c".to_string() => schema::Schema::Atomic(schema::Atomic::Double),
                                            },
                                            required: set!{"b".to_string(), "c".to_string()},
                                            additional_properties: false,
                                            ..Default::default()
                                            }
                                    )
                                },
                                required: set!{"a".to_string()},
                                additional_properties: false,
                                ..Default::default()
                                }
                        ),
                    },
                required: set!{"x".to_string()},
                additional_properties: false,
                ..Default::default()
            }
        ),
        ("foo", "bar3").into() => Schema::Document(
            schema::Document {
                keys: map! {
                    "d".to_string() => schema::Schema::Atomic(schema::Atomic::Integer),
                },
                required: set!{"d".to_string()},
                additional_properties: false,
                ..Default::default()
            }
        ),
        // Two aliases of the `nation` collection, used to model a self-join whose WHERE clause
        // references both correlated aliases (see
        // match_filter_over_lateral_inner_join_does_not_move_if_both_datasources_are_used).
        ("tpch", "n1").into() => nation_schema(),
        ("tpch", "n2").into() => nation_schema(),
    });
}

// A minimal `nation` schema exposing the `n_name` string field.
fn nation_schema() -> Schema {
    Schema::Document(schema::Document {
        keys: map! {
            "n_name".to_string() => Schema::Atomic(schema::Atomic::String),
        },
        required: set! {"n_name".to_string()},
        additional_properties: false,
        ..Default::default()
    })
}

// The native match-language condition for the WHERE clause
//     (n1.n_name = 'UNITED STATES' AND n2.n_name = 'JAPAN')
//  OR (n1.n_name = 'JAPAN' AND n2.n_name = 'UNITED STATES')
// referencing the `n1` and `n2` nation aliases.
fn nation_names_match_condition() -> crate::mir::MatchQuery {
    use crate::mir::{
        LiteralValue, MatchLanguageComparison, MatchLanguageComparisonOp, MatchLanguageLogical,
        MatchLanguageLogicalOp, MatchQuery, schema::SchemaCache,
    };
    use crate::util::mir_collection_field_path;

    let name_eq = |alias: &str, value: &str| {
        MatchQuery::Comparison(MatchLanguageComparison {
            function: MatchLanguageComparisonOp::Eq,
            input: Some(mir_collection_field_path(alias, vec!["n_name"])),
            arg: LiteralValue::String(value.to_string()),
            cache: SchemaCache::new(),
        })
    };
    let and = |args: Vec<MatchQuery>| {
        MatchQuery::Logical(MatchLanguageLogical {
            op: MatchLanguageLogicalOp::And,
            args,
            cache: SchemaCache::new(),
        })
    };

    MatchQuery::Logical(MatchLanguageLogical {
        op: MatchLanguageLogicalOp::Or,
        args: vec![
            and(vec![name_eq("n1", "UNITED STATES"), name_eq("n2", "JAPAN")]),
            and(vec![name_eq("n1", "JAPAN"), name_eq("n2", "UNITED STATES")]),
        ],
        cache: SchemaCache::new(),
    })
}

macro_rules! test_move_stage {
    ($func_name:ident, expected = $expected:expr, expected_changed = $expected_changed:expr, input = $input:expr,) => {
        #[test]
        fn $func_name() {
            #[allow(unused)]
            use crate::{
                catalog::Catalog,
                map,
                mir::{
                    self, ArraySource, Collection, Derived, EquiJoin,
                    Expression::{self, *},
                    FieldAccess, FieldPath, Filter, Group, Join, JoinType, LateralJoin, Limit,
                    LiteralValue,
                    LiteralValue::*,
                    MatchFilter, MatchLanguageComparison, MatchLanguageComparisonOp,
                    MatchLanguageLogical, MatchLanguageLogicalOp, MatchQuery, MqlStage, Offset,
                    Project, ReferenceExpr, ScalarFunction, ScalarFunctionApplication, Set,
                    SetOperation, Sort, SortSpecification, Stage, SubqueryComparison, SubqueryExpr,
                    TypeAssertionExpr, Unwind,
                    binding_tuple::{BindingTuple, Key},
                    optimizer::stage_movement::StageMovementOptimizer,
                    schema::{SchemaCache, SchemaCheckingMode, SchemaInferenceState},
                    visitor::Visitor,
                },
                schema::SchemaEnvironment,
                set, unchecked_unique_linked_hash_map,
                util::{
                    mir_collection, mir_collection_field_access,
                    mir_collection_field_access_multi_part, mir_collection_field_path,
                    mir_field_access, mir_field_access_multi_part, mir_field_path,
                },
            };
            #[allow(unused)]
            let input = $input;
            let expected = $expected;
            let (actual, actual_changed) = StageMovementOptimizer::move_stages(
                input,
                &SchemaInferenceState::new(
                    0,
                    SchemaEnvironment::new(),
                    &*CATALOG,
                    map! {},
                    SchemaCheckingMode::Relaxed,
                ),
            );
            assert_eq!($expected_changed, actual_changed);
            assert_eq!(expected, actual);
        }
    };
    (ignore = $ignore:expr, $func_name:ident, expected = $expected:expr, expected_changed = $expected_changed:expr, input = $input:expr,) => {
        #[ignore = $ignore]
        #[test]
        fn $func_name() {
            println!("I'm an ignored test being run anyway");
            assert!(true);
        }
    };
}

macro_rules! test_move_stage_no_op {
    ($func_name:ident, $input:expr) => {
        test_move_stage! { $func_name, expected = $input, expected_changed = false, input = $input, }
    };
}

test_move_stage_no_op!(
    limit_does_not_move_above_filter,
    Stage::Limit(Limit {
        source: Stage::Filter(Filter {
            source: mir_collection("foo", "bar"),
            condition: Expression::ScalarFunction(
                mir::ScalarFunctionApplication {
                    function: mir::ScalarFunction::Lt,
                    args: vec![
                        mir::Expression::Document(
                            unchecked_unique_linked_hash_map! {
                                "x".to_string() => mir::Expression::Literal(mir::LiteralValue::Integer(42)),
                            }.into()
                        ),
                        mir::Expression::Literal(mir::LiteralValue::Integer(42)),
                    ],
                    is_nullable: false,
                }
            ),
            cache: SchemaCache::new(),
        })
        .into(),
        limit: 10,
        cache: SchemaCache::new(),
    })
);

test_move_stage!(
    move_limit_above_projects,
    expected = Stage::Project(Project {
        is_add_fields: false,
        source: Stage::Project(Project {
            is_add_fields: false,
            source: Stage::Limit(Limit {
                source: mir_collection("foo", "bar"),
                limit: 42,
                cache: SchemaCache::new(),
            })
            .into(),
            expression: BindingTuple(map! {
                Key::bot(0) => mir::Expression::Document(
                    unchecked_unique_linked_hash_map! {
                        "x".to_string() => mir::Expression::Literal(mir::LiteralValue::Integer(42)),
                    }.into()
                )
            }),
            cache: SchemaCache::new(),
        })
        .into(),
        expression: BindingTuple(map! {
            Key::bot(0) => mir::Expression::Document(
                unchecked_unique_linked_hash_map! {
                    "x".to_string() => mir::Expression::Literal(mir::LiteralValue::Integer(43)),
                }.into()
            )
        }),
        cache: SchemaCache::new(),
    }),
    expected_changed = true,
    input = Stage::Limit(Limit {
        source: Stage::Project(Project {
            is_add_fields: false,
            source: Stage::Project(Project {
                is_add_fields: false,
                source: mir_collection("foo", "bar"),
                expression: BindingTuple(map! {
                    Key::bot(0) => mir::Expression::Document(
                        unchecked_unique_linked_hash_map! {
                            "x".to_string() => mir::Expression::Literal(mir::LiteralValue::Integer(42)),
                        }.into()
                    )
                }),
                cache: SchemaCache::new(),
            }).into(),
            expression: BindingTuple(map! {
                Key::bot(0) => mir::Expression::Document(
                    unchecked_unique_linked_hash_map! {
                        "x".to_string() => mir::Expression::Literal(mir::LiteralValue::Integer(43)),
                    }.into()
                )
            }),
            cache: SchemaCache::new(),
        })
        .into(),
        limit: 42,
        cache: SchemaCache::new(),
    }),
);

test_move_stage!(
    move_offsets_above_projects,
    expected = Stage::Project(Project {
                            is_add_fields: false,
        source: Stage::Project(Project {
                            is_add_fields: false,
            source: Stage::Offset(Offset {
                source: Stage::Offset(Offset {
                    source: mir_collection("foo", "bar"),
                    offset: 42,
                    cache: SchemaCache::new(),
                }).into(),
                offset: 44,
                cache: SchemaCache::new(),
            }).into(),
            expression: BindingTuple(map! {
                Key::bot(0) => mir::Expression::Document(
                    unchecked_unique_linked_hash_map! {
                        "x".to_string() => mir::Expression::Literal(mir::LiteralValue::Integer(42)),
                    }.into()
                )
            }),
            cache: SchemaCache::new(),
        }).into(),
        expression: BindingTuple(map! {
            Key::bot(0) => mir::Expression::Document(
                unchecked_unique_linked_hash_map! {
                    "x".to_string() => mir::Expression::Literal(mir::LiteralValue::Integer(43)),
                }.into()
            )
        }),
        cache: SchemaCache::new(),
    }),
    expected_changed = true,
    input = Stage::Offset(Offset {
        source: Stage::Offset(Offset {
            source: Stage::Project(Project {
                            is_add_fields: false,
                source: Stage::Project(Project {
                            is_add_fields: false,
                    source: mir_collection("foo", "bar"),
                    expression: BindingTuple(map! {
                        Key::bot(0) => mir::Expression::Document(
                            unchecked_unique_linked_hash_map! {
                                "x".to_string() => mir::Expression::Literal(mir::LiteralValue::Integer(42)),
                            }.into()
                        )
                    }),
                    cache: SchemaCache::new(),
                }).into(),
                expression: BindingTuple(map! {
                    Key::bot(0) => mir::Expression::Document(mir::DocumentExpr {
                        document: unchecked_unique_linked_hash_map! {
                            "x".to_string() => mir::Expression::Literal(mir::LiteralValue::Integer(43)),
                        },
                    })
                }),
                cache: SchemaCache::new(),
            })
            .into(),
            offset: 42,
            cache: SchemaCache::new(),
        }).into(),
        offset: 44,
        cache: SchemaCache::new(),
    }),
);

test_move_stage!(
    move_filter_above_projects,
    expected = Stage::Project(Project {
        is_add_fields: false,
        source: Stage::Project(Project {
            is_add_fields: false,
            source: Stage::Filter(Filter {
                source: mir_collection("foo", "bar"),
                condition: Expression::ScalarFunction(
                    mir::ScalarFunctionApplication {
                        function: mir::ScalarFunction::Lt,
                        args: vec![
                            mir::Expression::Document(
                                unchecked_unique_linked_hash_map! {
                                    "x".to_string() => mir::Expression::Literal(mir::LiteralValue::Integer(42)),
                                }.into()
                            ),
                            mir::Expression::Literal(mir::LiteralValue::Integer(42)),
                        ],
                        is_nullable: false,
                    }
                ),
                cache: SchemaCache::new(),
            }).into(),
            expression: BindingTuple(map! {
                Key::aliased("bar", 0u16) => mir::Expression::Document(
                    unchecked_unique_linked_hash_map! {
                        "x".to_string() => mir::Expression::Literal(mir::LiteralValue::Integer(42)),
                    }.into()
                ),
            }),
            cache: SchemaCache::new(),
        }).into(),
        expression: BindingTuple(map! {
            Key::bot(0) => mir::Expression::Reference(("bar", 0u16).into()),
        }),
        cache: SchemaCache::new(),
    }),
    expected_changed = true,
    input = Stage::Filter(Filter {
        source: Stage::Project(Project {
                        is_add_fields: false,
            source: Stage::Project(Project {
                        is_add_fields: false,
                source: mir_collection("foo", "bar"),
                expression: BindingTuple(map! {
                    Key::aliased("bar", 0u16) => mir::Expression::Document(
                        unchecked_unique_linked_hash_map! {
                            "x".to_string() => mir::Expression::Literal(mir::LiteralValue::Integer(42)),
                        }.into()
                    ),
                }),
                cache: SchemaCache::new(),
            }).into(),
            expression: BindingTuple(map! {
                Key::bot(0) => mir::Expression::Reference(("bar", 0u16).into()),
            }),
            cache: SchemaCache::new(),
        })
        .into(),
        condition: Expression::ScalarFunction(
            mir::ScalarFunctionApplication {
                function: mir::ScalarFunction::Lt,
                args: vec![
                    mir::Expression::Reference(Key::bot(0u16).into()),
                    mir::Expression::Literal(mir::LiteralValue::Integer(42)),
                ],
                is_nullable: false,
            }
        ),
        cache: SchemaCache::new(),
    }),
);

test_move_stage_no_op!(
    do_not_move_filter_above_opaque_defines,
    Stage::Limit(Limit {
        source: Stage::Filter(Filter {
            source: Stage::Unwind(Unwind {
                source: Stage::Project(Project {
                            is_add_fields: false,
                    source: mir_collection("foo", "bar"),
                    expression: BindingTuple(map! {
                        Key::aliased("bar", 0u16) => mir::Expression::Document(
                            unchecked_unique_linked_hash_map! {
                                "x".to_string() => mir::Expression::Literal(mir::LiteralValue::Integer(42)),
                            }.into()
                        ),
                    }),
                    cache: SchemaCache::new(),
                }).into(),
                path: mir_field_path("__bot__", vec!["x"]),
                index: None,
                outer: false,
                cache: SchemaCache::new(),
                is_prefiltered: false,
            })
            .into(),
            condition: Expression::ScalarFunction(
                mir::ScalarFunctionApplication {
                    function: mir::ScalarFunction::Lt,
                    args: vec![
                        *mir_field_access("__bot__", "x", true),
                        mir::Expression::Literal(mir::LiteralValue::Integer(42)),
                    ],
                    is_nullable: true,
                }
            ),
            cache: SchemaCache::new(),
        }).into(),
        limit: 10,
        cache: SchemaCache::new(),
    })
);

test_move_stage_no_op!(
    do_not_move_sort_above_project_when_nonsubstitutable_complex_expression_is_used,
    Stage::Limit(Limit {
        source: Stage::Sort(Sort {
            source: Stage::Project(Project {
                            is_add_fields: false,
                source: mir_collection("foo", "bar"),
                expression: BindingTuple(map! {
                    Key::bot(0u16) => mir::Expression::Document(
                        unchecked_unique_linked_hash_map! {
                            "y".to_string() => mir::Expression::ScalarFunction(mir::ScalarFunctionApplication {
                                function: mir::ScalarFunction::Add,
                                args: vec![],
                                is_nullable: true,
                            }),
                       }.into()
                    ),
               }),
               cache: SchemaCache::new(),
           }).into(),
           specs: vec![
               SortSpecification::Asc(mir_field_path("__bot__", vec!["y"])),
           ],
           cache: SchemaCache::new(),
        }).into(),
        limit: 10,
        cache: SchemaCache::new(),
    })
);

test_move_stage!(
    move_sort_above_project_when_substitutable_complex_expression_is_used,
    expected = Stage::Project(Project {
        is_add_fields: false,
        source: Stage::Sort(Sort {
            source: mir_collection("foo", "bar"),
            specs: vec![SortSpecification::Asc(mir_field_path("bar", vec!["y"]))],
            cache: SchemaCache::new(),
        })
        .into(),
        expression: BindingTuple(map! {
            Key::bot(0u16) => mir::Expression::Document(
                unchecked_unique_linked_hash_map! {
                    "y".to_string() => *mir_field_access("bar", "y", true),
                }.into()
            ),
        }),
        cache: SchemaCache::new(),
    }),
    expected_changed = true,
    input = Stage::Sort(Sort {
        source: Stage::Project(Project {
            is_add_fields: false,
            source: mir_collection("foo", "bar"),
            expression: BindingTuple(map! {
                 Key::bot(0u16) => mir::Expression::Document(
                    unchecked_unique_linked_hash_map! {
                         "y".to_string() => *mir_field_access("bar", "y", true),
                    }.into()
                ),
            }),
            cache: SchemaCache::new(),
        })
        .into(),
        specs: vec![SortSpecification::Asc(mir_field_path("__bot__", vec!["y"]))],
        cache: SchemaCache::new(),
    }),
);

test_move_stage!(
    move_limit_above_project_when_substitutable_complex_expression_is_used,
    expected = Stage::Project(Project {
        is_add_fields: false,
        source: Stage::Limit(Limit {
            source: mir_collection("foo", "bar"),
            limit: 10,
            cache: SchemaCache::new(),
        })
        .into(),
        expression: BindingTuple(map! {
            Key::bot(0u16) => mir::Expression::Document(
                unchecked_unique_linked_hash_map! {
                    "y".to_string() => *mir_field_access("bar", "y", true),
                }.into()
            ),
        }),
        cache: SchemaCache::new(),
    }),
    expected_changed = true,
    input = Stage::Limit(Limit {
        source: Stage::Project(Project {
            is_add_fields: false,
            source: mir_collection("foo", "bar"),
            expression: BindingTuple(map! {
                 Key::bot(0u16) => mir::Expression::Document(
                    unchecked_unique_linked_hash_map! {
                         "y".to_string() => *mir_field_access("bar", "y", true),
                    }.into()
                ),
            }),
            cache: SchemaCache::new(),
        })
        .into(),
        limit: 10,
        cache: SchemaCache::new(),
    }),
);

test_move_stage!(
    move_match_filter_above_project_when_substitutable_complex_expression_is_used,
    expected = Stage::Project(Project {
        is_add_fields: false,
        source: Stage::MqlIntrinsic(MqlStage::MatchFilter(Box::new(MatchFilter {
            source: mir_collection("foo", "bar"),
            condition: MatchQuery::Comparison(MatchLanguageComparison {
                function: MatchLanguageComparisonOp::Eq,
                input: Some(mir_field_path("bar", vec!["y"])),
                arg: LiteralValue::Integer(43),
                cache: SchemaCache::new(),
            }),
            cache: SchemaCache::new(),
        })))
        .into(),
        expression: BindingTuple(map! {
            Key::bot(0u16) => mir::Expression::Document(
                unchecked_unique_linked_hash_map! {
                    "y".to_string() => *mir_field_access("bar", "y", true),
                }.into()
            ),
        }),
        cache: SchemaCache::new(),
    }),
    expected_changed = true,
    input = Stage::MqlIntrinsic(MqlStage::MatchFilter(Box::new(MatchFilter {
        source: Stage::Project(Project {
            is_add_fields: false,
            source: mir_collection("foo", "bar"),
            expression: BindingTuple(map! {
                 Key::bot(0u16) => mir::Expression::Document(
                    unchecked_unique_linked_hash_map! {
                         "y".to_string() => *mir_field_access("bar", "y", true),
                    }.into()
                ),
            }),
            cache: SchemaCache::new(),
        })
        .into(),
        condition: MatchQuery::Comparison(MatchLanguageComparison {
            function: MatchLanguageComparisonOp::Eq,
            input: Some(mir_field_path("__bot__", vec!["y"])),
            arg: LiteralValue::Integer(43),
            cache: SchemaCache::new(),
        }),
        cache: SchemaCache::new(),
    }))),
);

test_move_stage!(
    move_sorts_above_project_will_not_reorder_sort_to_sort,
    expected = Stage::Project(Project {
        is_add_fields: false,
        source: Stage::Sort(Sort {
            source: Stage::Sort(Sort {
                source: mir_collection("foo", "bar"),
                specs: vec![SortSpecification::Asc(mir_field_path(
                    "bar",
                    vec!["x", "a"]
                ))],
                cache: SchemaCache::new(),
            })
            .into(),
            specs: vec![SortSpecification::Desc(mir_field_path(
                "bar",
                vec!["x", "b"],
            ))],
            cache: SchemaCache::new(),
        })
        .into(),
        expression: BindingTuple(map! {
            Key::aliased("bar", 0u16) => *mir_field_access("bar", "x", true),
        }),
        cache: SchemaCache::new(),
    }),
    expected_changed = true,
    input = Stage::Sort(Sort {
        source: Stage::Sort(Sort {
            source: Stage::Project(Project {
                is_add_fields: false,
                source: mir_collection("foo", "bar"),
                expression: BindingTuple(map! {
                    Key::aliased("bar", 0u16) => *mir_field_access("bar", "x", true),
                }),
                cache: SchemaCache::new(),
            })
            .into(),
            specs: vec![SortSpecification::Asc(mir_field_path("bar", vec!["a"],))],
            cache: SchemaCache::new(),
        })
        .into(),
        specs: vec![SortSpecification::Desc(mir_field_path("bar", vec!["b"],))],
        cache: SchemaCache::new(),
    }),
);

test_move_stage!(
    move_sorts_above_project_but_not_above_group,
    expected = Stage::Project(Project {
        is_add_fields: false,
        source: Stage::Sort(Sort {
            source: Stage::Group(Group {
                source: mir_collection("foo", "bar"),
                cache: SchemaCache::new(),
                keys: vec![],
                aggregations: vec![],
                scope: 0
            })
            .into(),
            specs: vec![SortSpecification::Desc(mir_field_path(
                "bar",
                vec!["x", "b"],
            ))],
            cache: SchemaCache::new(),
        })
        .into(),
        expression: BindingTuple(map! {
            Key::aliased("bar", 0u16) => *mir_field_access("bar", "x", true),
        }),
        cache: SchemaCache::new(),
    }),
    expected_changed = true,
    input = Stage::Sort(Sort {
        source: Stage::Project(Project {
            is_add_fields: false,
            source: Stage::Group(Group {
                source: mir_collection("foo", "bar"),
                cache: SchemaCache::new(),
                keys: vec![],
                aggregations: vec![],
                scope: 0
            })
            .into(),
            expression: BindingTuple(map! {
                Key::aliased("bar", 0u16) => *mir_field_access("bar", "x", true),
            }),
            cache: SchemaCache::new(),
        })
        .into(),
        specs: vec![SortSpecification::Desc(mir_field_path("bar", vec!["b"],))],
        cache: SchemaCache::new(),
    }),
);

test_move_stage!(
    move_filters_above_project_will_reorder_filter_to_filter,
    expected = Stage::Project(Project {
            is_add_fields: false,
            source: Stage::Filter(Filter {
            source: Stage::Filter(Filter {
                source: mir_collection("foo", "bar"),
                condition: Expression::ScalarFunction(
                    mir::ScalarFunctionApplication {
                        function: mir::ScalarFunction::Lt,
                        args: vec![
                            mir::Expression::Document(
                                unchecked_unique_linked_hash_map! {
                                    "x".to_string() => mir::Expression::Literal(mir::LiteralValue::Integer(42)),
                                }.into()
                            ),
                            mir::Expression::Literal(mir::LiteralValue::Integer(42)),
                        ],
                        is_nullable: false,
                }),
                cache: SchemaCache::new(),
            }).into(),
            condition: Expression::ScalarFunction(
                mir::ScalarFunctionApplication {
                    function: mir::ScalarFunction::Lt,
                    args: vec![
                        mir::Expression::Document(
                            unchecked_unique_linked_hash_map! {
                                "x".to_string() => mir::Expression::Literal(mir::LiteralValue::Integer(42)),
                            }.into()
                        ),
                        mir::Expression::Literal(mir::LiteralValue::Integer(54)),
                    ],
                    is_nullable: false,
                }
            ),
            cache: SchemaCache::new(),
        }).into(),
        expression: BindingTuple(map! {
            Key::aliased("bar", 0u16) => mir::Expression::Document(
                unchecked_unique_linked_hash_map! {
                    "x".to_string() => mir::Expression::Literal(mir::LiteralValue::Integer(42)),
                }.into()
            ),
        }),
        cache: SchemaCache::new(),
    }),
    expected_changed = true,
    input = Stage::Filter(Filter {
        source: Stage::Filter(Filter {
            source: Stage::Project(Project {
                        is_add_fields: false,
                source: mir_collection("foo", "bar"),
                expression: BindingTuple(map! {
                    Key::aliased("bar", 0u16) => mir::Expression::Document(
                        unchecked_unique_linked_hash_map! {
                            "x".to_string() => mir::Expression::Literal(mir::LiteralValue::Integer(42)),
                        }.into()
                    ),
                }),
                cache: SchemaCache::new(),
            }).into(),
                condition: Expression::ScalarFunction(
                    mir::ScalarFunctionApplication {
                    function: mir::ScalarFunction::Lt,
                    args: vec![
                        mir::Expression::Reference(Key::aliased("bar", 0u16).into()),
                        mir::Expression::Literal(mir::LiteralValue::Integer(54)),
                    ],
                    is_nullable: false,
                },
                ),
            cache: SchemaCache::new(),
        })
        .into(),
        condition: Expression::ScalarFunction(
            mir::ScalarFunctionApplication {
                function: mir::ScalarFunction::Lt,
                args: vec![
                    mir::Expression::Reference(Key::aliased("bar", 0u16).into()),
                    mir::Expression::Literal(mir::LiteralValue::Integer(42)),
                ],
                is_nullable: false,
            },
        ),
        cache: SchemaCache::new(),
    }),
);

test_move_stage!(
    only_moving_filter_above_filter_does_not_register_as_a_change,
    expected = Stage::Filter(Filter {
        source: Box::new(Stage::Filter(Filter {
            source: mir_collection("foo", "bar"),
            condition: Expression::Literal(LiteralValue::Boolean(false)),
            cache: SchemaCache::new(),
        })),
        condition: Expression::Literal(LiteralValue::Boolean(true)),
        cache: SchemaCache::new(),
    }),
    expected_changed = false,
    input = Stage::Filter(Filter {
        source: Box::new(Stage::Filter(Filter {
            source: mir_collection("foo", "bar"),
            condition: Expression::Literal(LiteralValue::Boolean(true)),
            cache: SchemaCache::new(),
        })),
        condition: Expression::Literal(LiteralValue::Boolean(false)),
        cache: SchemaCache::new(),
    }),
);

test_move_stage!(
    move_filter_right_above_join_and_projects,
    expected = Stage::Limit(Limit {
        source: Stage::Join( Join {
            left: Stage::Project(Project {
                            is_add_fields: false,
                source: mir_collection("foo", "bar"),
                expression: BindingTuple(map! {
                    // In any real query, "bar" will be bound to a Document, but we just use a
                    // Literal for simplicity.
                    Key::aliased("bar", 0u16) => mir::Expression::Document(
                        unchecked_unique_linked_hash_map! {
                            "x".to_string() => mir::Expression::Literal(mir::LiteralValue::Integer(42)),
                        }.into()
                    ),
                }),
                cache: SchemaCache::new(),
            }).into(),
            right: Stage::Project(Project {
                            is_add_fields: false,
                source: Stage::Filter(Filter {
                    source: mir_collection("foo", "bar2"),
                    condition: Expression::ScalarFunction(
                        mir::ScalarFunctionApplication {
                            function: mir::ScalarFunction::Lt,
                            args: vec![
                                mir::Expression::Document(
                                    unchecked_unique_linked_hash_map! {
                                        "x".to_string() => mir::Expression::Literal(mir::LiteralValue::Integer(42)),
                                    }.into()
                                ),
                                mir::Expression::Literal(mir::LiteralValue::Integer(42)),
                            ],
                            is_nullable: false,
                        }
                    ),
                    cache: SchemaCache::new(),
                }).into(),
                expression: BindingTuple(map! {
                    // In any real query, "bar" will be bound to a Document, but we just use a
                    // Literal for simplicity.
                    Key::aliased("bar2", 0u16) => mir::Expression::Document(
                        unchecked_unique_linked_hash_map! {
                            "x".to_string() => mir::Expression::Literal(mir::LiteralValue::Integer(42)),
                        }.into()
                    ),
                }),
                cache: SchemaCache::new(),
            }).into(),
            condition: None,
            join_type: JoinType::Inner,
            cache: SchemaCache::new(),
        })
        .into(),
        limit: 10,
        cache: SchemaCache::new(),
    }),
    expected_changed = true,
    input = Stage::Limit(Limit {
        source: Stage::Filter(Filter {
            source: Stage::Join( Join {
                left: Stage::Project(Project {
                            is_add_fields: false,
                    source: mir_collection("foo", "bar"),
                    expression: BindingTuple(map! {
                        // In any real query, "bar" will be bound to a Document, but we just use a
                        // Literal for simplicity.
                        Key::aliased("bar", 0u16) => mir::Expression::Document(
                            unchecked_unique_linked_hash_map! {
                                "x".to_string() => mir::Expression::Literal(mir::LiteralValue::Integer(42)),
                            }.into()
                        ),
                    }),
                    cache: SchemaCache::new(),
                }).into(),
                right: Stage::Project(Project {
                            is_add_fields: false,
                    source: mir_collection("foo", "bar2"),
                    expression: BindingTuple(map! {
                        // In any real query, "bar" will be bound to a Document, but we just use a
                        // Literal for simplicity.
                        Key::aliased("bar2", 0u16) => mir::Expression::Document(
                            unchecked_unique_linked_hash_map! {
                                "x".to_string() => mir::Expression::Literal(mir::LiteralValue::Integer(42)),
                            }.into()
                        ),
                    }),
                    cache: SchemaCache::new(),
                }).into(),
                condition: None,
                join_type: JoinType::Inner,
                cache: SchemaCache::new(),
            })
            .into(),
            condition: Expression::ScalarFunction(
                mir::ScalarFunctionApplication {
                    function: mir::ScalarFunction::Lt,
                    args: vec![
                        mir::Expression::Reference(Key::aliased("bar2", 0u16).into()),
                        mir::Expression::Literal(mir::LiteralValue::Integer(42)),
                    ],
                    is_nullable: false,
                }
            ),
            cache: SchemaCache::new(),
        }).into(),
        limit: 10,
        cache: SchemaCache::new(),
    }),
);

test_move_stage!(
    move_filter_under_join_into_none_on,
    expected = Stage::Join(Join {
        left: mir_collection("foo", "bar"),
        right: mir_collection("foo", "bar2"),
        condition: Some(Expression::ScalarFunction(mir::ScalarFunctionApplication {
            function: mir::ScalarFunction::Lt,
            args: vec![
                mir::Expression::Reference(Key::collection("bar", 0u16).into()),
                mir::Expression::Reference(Key::collection("bar2", 0u16).into()),
            ],
            is_nullable: true,
        })),
        join_type: JoinType::Inner,
        cache: SchemaCache::new(),
    }),
    expected_changed = true,
    input = Stage::Filter(Filter {
        source: Stage::Join(Join {
            left: mir_collection("foo", "bar"),
            right: mir_collection("foo", "bar2"),
            condition: None,
            join_type: JoinType::Inner,
            cache: SchemaCache::new(),
        })
        .into(),
        condition: Expression::ScalarFunction(mir::ScalarFunctionApplication::new(
            mir::ScalarFunction::Lt,
            vec![
                mir::Expression::Reference(Key::collection("bar", 0u16).into()),
                mir::Expression::Reference(Key::collection("bar2", 0u16).into()),
            ],
        )),
        cache: SchemaCache::new(),
    }),
);

test_move_stage_no_op!(
    do_not_move_filter_under_left_join_into_on_when_filter_uses_rhs,
    Stage::Filter(Filter {
        source: Stage::Join(Join {
            left: mir_collection("foo", "bar"),
            right: mir_collection("foo", "bar2"),
            condition: None,
            join_type: JoinType::Left,
            cache: SchemaCache::new(),
        })
        .into(),
        condition: Expression::ScalarFunction(mir::ScalarFunctionApplication::new(
            mir::ScalarFunction::Lt,
            vec![
                mir::Expression::Reference(Key::collection("bar", 0u16).into()),
                mir::Expression::Reference(Key::collection("bar2", 0u16).into()),
            ],
        )),
        cache: SchemaCache::new(),
    })
);

test_move_stage!(
    move_filter_under_left_join_into_lhs_when_filter_does_not_use_rhs,
    expected = Stage::Join(Join {
        left: Stage::Filter(Filter {
            source: mir_collection("foo", "bar"),
            condition: Expression::ScalarFunction(mir::ScalarFunctionApplication {
                function: mir::ScalarFunction::Lt,
                args: vec![
                    mir::Expression::Reference(Key::collection("bar", 0u16).into()),
                    mir::Expression::Reference(Key::collection("bar", 0u16).into()),
                ],
                is_nullable: true,
            }),
            cache: SchemaCache::new(),
        })
        .into(),
        right: mir_collection("foo", "bar2"),
        condition: None,
        join_type: JoinType::Left,
        cache: SchemaCache::new(),
    }),
    expected_changed = true,
    input = Stage::Filter(Filter {
        source: Stage::Join(Join {
            left: mir_collection("foo", "bar"),
            right: mir_collection("foo", "bar2"),
            condition: None,
            join_type: JoinType::Left,
            cache: SchemaCache::new(),
        })
        .into(),
        condition: Expression::ScalarFunction(mir::ScalarFunctionApplication::new(
            mir::ScalarFunction::Lt,
            vec![
                mir::Expression::Reference(Key::collection("bar", 0u16).into()),
                mir::Expression::Reference(Key::collection("bar", 0u16).into()),
            ],
        )),
        cache: SchemaCache::new(),
    }),
);

test_move_stage!(
    move_filter_under_join_into_some_on,
    expected = Stage::Join(Join {
        left: mir_collection("foo", "bar"),
        right: mir_collection("foo", "bar2"),
        condition: Some(Expression::ScalarFunction(mir::ScalarFunctionApplication {
            function: mir::ScalarFunction::And,
            args: vec![
                mir::Expression::Literal(mir::LiteralValue::Integer(42)),
                Expression::ScalarFunction(mir::ScalarFunctionApplication {
                    function: mir::ScalarFunction::Lt,
                    args: vec![
                        mir::Expression::Reference(Key::collection("bar", 0u16).into()),
                        mir::Expression::Reference(Key::collection("bar2", 0u16).into()),
                    ],
                    is_nullable: false,
                })
            ],
            is_nullable: false,
        })),
        join_type: JoinType::Inner,
        cache: SchemaCache::new(),
    }),
    expected_changed = true,
    input = Stage::Filter(Filter {
        source: Stage::Join(Join {
            left: mir_collection("foo", "bar"),
            right: mir_collection("foo", "bar2"),
            condition: Some(mir::Expression::Literal(mir::LiteralValue::Integer(42))),
            join_type: JoinType::Inner,
            cache: SchemaCache::new(),
        })
        .into(),
        condition: Expression::ScalarFunction(mir::ScalarFunctionApplication {
            function: mir::ScalarFunction::Lt,
            args: vec![
                mir::Expression::Reference(Key::collection("bar", 0u16).into()),
                mir::Expression::Reference(Key::collection("bar2", 0u16).into()),
            ],
            is_nullable: false,
        }),
        cache: SchemaCache::new(),
    }),
);

test_move_stage!(
    move_filter_left_above_join_and_projects,
    expected = Stage::Limit(Limit {
        source: Stage::Join( Join {
            left: Stage::Project(Project {
                            is_add_fields: false,
                source: Stage::Filter(Filter {
                    source: mir_collection("foo", "bar"),
                    condition: Expression::ScalarFunction(
                        mir::ScalarFunctionApplication {
                            function: mir::ScalarFunction::Lt,
                            args: vec![
                                mir::Expression::FieldAccess(mir::FieldAccess {
                                    expr: mir::Expression::Document(
                                        unchecked_unique_linked_hash_map! {
                                            "x".to_string() => mir::Expression::Literal(mir::LiteralValue::Integer(42)),
                                        }.into()
                                    ).into(),
                                    field: "x".into(),
                                    is_nullable: true,
                                }),
                                mir::Expression::Literal(mir::LiteralValue::Integer(42)),
                            ],
                            is_nullable: true,
                        }
                    ),
                    cache: SchemaCache::new(),
                }).into(),
                expression: BindingTuple(map! {
                    Key::aliased("bar", 0u16) => mir::Expression::Document(
                        unchecked_unique_linked_hash_map! {
                            "x".to_string() => mir::Expression::Literal(mir::LiteralValue::Integer(42)),
                        }.into()
                    ),
                }),
                cache: SchemaCache::new(),
            }).into(),
            right: Stage::Project(Project {
                            is_add_fields: false,
                source: mir_collection("foo", "bar2"),
                expression: BindingTuple(map! {
                    // In any real query, "bar" will be bound to a Document, but we just use a
                    // Literal for simplicity.
                    Key::aliased("bar2", 0u16) => mir::Expression::Document(
                        unchecked_unique_linked_hash_map! {
                            "x".to_string() => mir::Expression::Literal(mir::LiteralValue::Integer(42)),
                        }.into()),
                }),
                cache: SchemaCache::new(),
            }).into(),
            condition: None,
            join_type: JoinType::Inner,
            cache: SchemaCache::new(),
        })
        .into(),
        limit: 10,
        cache: SchemaCache::new(),
    }),
    expected_changed = true,
    input = Stage::Limit(Limit {
        source: Stage::Filter(Filter {
            source: Stage::Join( Join {
                left: Stage::Project(Project {
                            is_add_fields: false,
                    source: mir_collection("foo", "bar"),
                    expression: BindingTuple(map! {
                        Key::aliased("bar", 0u16) => mir::Expression::Document(
                            unchecked_unique_linked_hash_map! {
                                "x".to_string() => mir::Expression::Literal(mir::LiteralValue::Integer(42)),
                            }.into()
                        ),
                    }),
                    cache: SchemaCache::new(),
                }).into(),
                right: Stage::Project(Project {
                            is_add_fields: false,
                    source: mir_collection("foo", "bar2"),
                    expression: BindingTuple(map! {
                        // In any real query, "bar" will be bound to a Document, but we just use a
                        // Literal for simplicity.
                        Key::aliased("bar2", 0u16) => mir::Expression::Document(
                            unchecked_unique_linked_hash_map! {
                                "x".to_string() => mir::Expression::Literal(mir::LiteralValue::Integer(42)),
                            }.into()
                        ),
                    }),
                    cache: SchemaCache::new(),
                }).into(),
                condition: None,
                join_type: JoinType::Inner,
                cache: SchemaCache::new(),
            })
            .into(),
            condition: Expression::ScalarFunction(
                mir::ScalarFunctionApplication {
                    function: mir::ScalarFunction::Lt,
                    args: vec![
                        *mir_field_access("bar", "x", true),
                        mir::Expression::Literal(mir::LiteralValue::Integer(42)),
                    ],
                    is_nullable: true,
                }
            ),
            cache: SchemaCache::new(),
        }).into(),
        limit: 10,
        cache: SchemaCache::new(),
    }),
);

test_move_stage!(
    move_filter_right_above_set_and_projects,
    expected = Stage::Limit(Limit {
        source: Stage::Set( Set {
            left: Stage::Project(Project {
                            is_add_fields: false,
                source: mir_collection("foo", "bar"),
                expression: BindingTuple(map! {
                    // In any real query, "bar" will be bound to a Document, but we just use a
                    // Literal for simplicity.
                    Key::aliased("bar", 0u16) => mir::Expression::Document(
                        unchecked_unique_linked_hash_map! {
                            "x".to_string() => mir::Expression::Literal(mir::LiteralValue::Integer(42)),
                        }.into()
                    ),
                }),
                cache: SchemaCache::new(),
            }).into(),
            right: Stage::Project(Project {
                            is_add_fields: false,
                source: Stage::Filter(Filter {
                    source: mir_collection("foo", "bar2"),
                    condition: Expression::ScalarFunction(
                        mir::ScalarFunctionApplication {
                            function: mir::ScalarFunction::Lt,
                            args: vec![
                                mir::Expression::Document(
                                    unchecked_unique_linked_hash_map! {
                                        "x".to_string() => mir::Expression::Literal(mir::LiteralValue::Integer(42)),
                                    }.into()
                                ),
                                mir::Expression::Literal(mir::LiteralValue::Integer(42)),
                            ],
                            is_nullable: false,
                        }
                    ),
                    cache: SchemaCache::new(),
                }).into(),
                expression: BindingTuple(map! {
                    // In any real query, "bar" will be bound to a Document, but we just use a
                    // Literal for simplicity.
                    Key::aliased("bar2", 0u16) => mir::Expression::Document(
                        unchecked_unique_linked_hash_map! {
                            "x".to_string() => mir::Expression::Literal(mir::LiteralValue::Integer(42)),
                        }.into()
                    ),
                }),
                cache: SchemaCache::new(),
            }).into(),
            operation: SetOperation::UnionAll,
            cache: SchemaCache::new(),
        })
        .into(),
        limit: 10,
        cache: SchemaCache::new(),
    }),
    expected_changed = true,
    input = Stage::Limit(Limit {
        source: Stage::Filter(Filter {
            source: Stage::Set( Set {
                left: Stage::Project(Project {
                            is_add_fields: false,
                    source: mir_collection("foo", "bar"),
                    expression: BindingTuple(map! {
                        // In any real query, "bar" will be bound to a Document, but we just use a
                        // Literal for simplicity.
                        Key::aliased("bar", 0u16) => mir::Expression::Document(
                            unchecked_unique_linked_hash_map! {
                                "x".to_string() => mir::Expression::Literal(mir::LiteralValue::Integer(42)),
                            }.into()),
                    }),
                    cache: SchemaCache::new(),
                }).into(),
                right: Stage::Project(Project {
                            is_add_fields: false,
                    source: mir_collection("foo", "bar2"),
                    expression: BindingTuple(map! {
                        // In any real query, "bar" will be bound to a Document, but we just use a
                        // Literal for simplicity.
                        Key::aliased("bar2", 0u16) => mir::Expression::Document(
                            unchecked_unique_linked_hash_map! {
                                "x".to_string() => mir::Expression::Literal(mir::LiteralValue::Integer(42)),
                            }.into()
                        ),
                    }),
                    cache: SchemaCache::new(),
                }).into(),
                operation: SetOperation::UnionAll,
                cache: SchemaCache::new(),
            })
            .into(),
            condition: Expression::ScalarFunction(mir::ScalarFunctionApplication {
                    function: mir::ScalarFunction::Lt,
                    args: vec![
                        mir::Expression::Reference(Key::aliased("bar2", 0u16).into()),
                        mir::Expression::Literal(mir::LiteralValue::Integer(42)),
                    ],
                    is_nullable: false
            }),
            cache: SchemaCache::new(),
        }).into(),
        limit: 10,
        cache: SchemaCache::new(),
    }),
);

test_move_stage!(
    move_filter_left_above_set_and_projects,
    expected = Stage::Limit(Limit {
        source: Stage::Set( Set {
            left: Stage::Project(Project {
                            is_add_fields: false,
                source: Stage::Filter(Filter {
                    source: mir_collection("foo", "bar"),
                    condition: Expression::ScalarFunction(
                        mir::ScalarFunctionApplication::new(
                            mir::ScalarFunction::Lt,
                            vec![
                                mir::Expression::Document(
                                    unchecked_unique_linked_hash_map! {
                                        "x".to_string() => mir::Expression::Literal(mir::LiteralValue::Integer(42)),
                                    }.into()
                                ),
                                mir::Expression::Literal(mir::LiteralValue::Integer(42)),
                            ],
                        )
                    ),
                    cache: SchemaCache::new(),
                }).into(),
                expression: BindingTuple(map! {
                    // In any real query, "bar" will be bound to a Document, but we just use a
                    // Literal for simplicity.
                    Key::aliased("bar", 0u16) => mir::Expression::Document(
                        unchecked_unique_linked_hash_map! {
                            "x".to_string() => mir::Expression::Literal(mir::LiteralValue::Integer(42)),
                        }.into()
                    ),
                }),
                cache: SchemaCache::new(),
            }).into(),
            right: Stage::Project(Project {
                            is_add_fields: false,
                source: mir_collection("foo", "bar2"),
                expression: BindingTuple(map! {
                    // In any real query, "bar" will be bound to a Document, but we just use a
                    // Literal for simplicity.
                    Key::aliased("bar2", 0u16) => mir::Expression::Document(
                        unchecked_unique_linked_hash_map! {
                            "x".to_string() => mir::Expression::Literal(mir::LiteralValue::Integer(42)),
                        }.into()
                    ),
                }),
                cache: SchemaCache::new(),
            }).into(),
            operation: SetOperation::UnionAll,
            cache: SchemaCache::new(),
        })
        .into(),
        limit: 10,
        cache: SchemaCache::new(),
    }),
    expected_changed = true,
    input = Stage::Limit(Limit {
        source: Stage::Filter(Filter {
            source: Stage::Set(Set {
                left: Stage::Project(Project {
                            is_add_fields: false,
                    source: mir_collection("foo", "bar"),
                    expression: BindingTuple(map! {
                        Key::aliased("bar", 0u16) => mir::Expression::Document(
                            unchecked_unique_linked_hash_map! {
                                "x".to_string() => mir::Expression::Literal(mir::LiteralValue::Integer(42)),
                            }.into()
                        ),
                    }),
                    cache: SchemaCache::new(),
                }).into(),
                right: Stage::Project(Project {
                            is_add_fields: false,
                    source: mir_collection("foo", "bar2"),
                    expression: BindingTuple(map! {
                        // In any real query, "bar" will be bound to a Document, but we just use a
                        // Literal for simplicity.
                        Key::aliased("bar2", 0u16) => mir::Expression::Document(
                            unchecked_unique_linked_hash_map! {
                                "x".to_string() => mir::Expression::Literal(mir::LiteralValue::Integer(42)),
                            }.into()
                        ),
                    }),
                    cache: SchemaCache::new(),
                }).into(),
                operation: SetOperation::UnionAll,
                cache: SchemaCache::new(),
            })
            .into(),
            condition: Expression::ScalarFunction(
                mir::ScalarFunctionApplication::new(mir::ScalarFunction::Lt,vec![
                        mir::Expression::Reference(Key::aliased("bar", 0u16).into()),
                        mir::Expression::Literal(mir::LiteralValue::Integer(42)),
                    ],)
            ),
            cache: SchemaCache::new(),
        }).into(),
        limit: 10,
        cache: SchemaCache::new(),
    }),
);

test_move_stage!(
    move_filter_into_derived_query,
    expected = Stage::Derived(Derived {
        source: Box::new(Stage::Project(Project {
            is_add_fields: false,
            source: Box::new(Stage::Project(Project {
                is_add_fields: false,
                source: Box::new(Stage::Filter(Filter {
                    source: mir_collection("foo", "bar"),
                    condition: Expression::ScalarFunction(mir::ScalarFunctionApplication {
                        function: mir::ScalarFunction::Lt,
                        args: vec![
                            Expression::FieldAccess(FieldAccess {
                                expr: Box::new(Expression::Reference(("bar", 1u16).into())),
                                field: "y".to_string(),
                                is_nullable: true,
                            }),
                            Expression::Literal(LiteralValue::Integer(100)),
                        ],
                        is_nullable: false,
                    }),
                    cache: SchemaCache::new(),
                })),
                expression: BindingTuple(map! {
                    Key::aliased("bar", 1u16) => Expression::Reference(("bar", 1u16).into()),
                }),
                cache: SchemaCache::new(),
            })),
            expression: BindingTuple(map! {
                Key::aliased("bar", 0u16) => Expression::Reference(("bar", 1u16).into()),
            }),
            cache: SchemaCache::new(),
        })),
        cache: SchemaCache::new(),
    }),
    expected_changed = true,
    input = Stage::Filter(Filter {
        source: Box::new(Stage::Derived(Derived {
            source: Box::new(Stage::Project(Project {
                is_add_fields: false,
                source: Box::new(Stage::Project(Project {
                    is_add_fields: false,
                    source: mir_collection("foo", "bar"),
                    expression: BindingTuple(map! {
                        Key::aliased("bar", 1u16) => Expression::Reference(("bar", 1u16).into()),
                    }),
                    cache: SchemaCache::new(),
                })),
                expression: BindingTuple(map! {
                    Key::aliased("bar", 0u16) => Expression::Reference(("bar", 1u16).into()),
                }),
                cache: SchemaCache::new(),
            })),
            cache: SchemaCache::new(),
        })),
        condition: Expression::ScalarFunction(mir::ScalarFunctionApplication {
            function: mir::ScalarFunction::Lt,
            args: vec![
                *mir_field_access("bar", "y", true),
                Expression::Literal(LiteralValue::Integer(100)),
            ],
            is_nullable: false,
        }),
        cache: SchemaCache::new(),
    }),
);

test_move_stage!(
    move_two_filters_under_join_one_into_none_on_and_other_filter_above_join_because_filters_can_reorder,
    expected = Stage::Join(Join {
        left: Stage::Filter(Filter {
            source: mir_collection("foo", "bar"),
            condition: Expression::ScalarFunction(mir::ScalarFunctionApplication::new(
                mir::ScalarFunction::Eq,
                vec![
                    mir::Expression::Reference(Key::collection("bar", 0u16).into()),
                    mir::Expression::Literal(mir::LiteralValue::Integer(42)),
                ],
            )),
            cache: SchemaCache::new(),
        })
        .into(),
        right: mir_collection("foo", "bar2"),
        condition: Some(Expression::ScalarFunction(mir::ScalarFunctionApplication {
            function: mir::ScalarFunction::Lt,
            args: vec![
                mir::Expression::Reference(Key::collection("bar", 0u16).into()),
                mir::Expression::Reference(Key::collection("bar2", 0u16).into()),
            ],
            is_nullable: true
        })),
        join_type: JoinType::Inner,
        cache: SchemaCache::new(),
    }),
    expected_changed = true,
    input = Stage::Filter(Filter {
        source: Stage::Filter(Filter {
            source: Stage::Join(Join {
                left: mir_collection("foo", "bar"),
                right: mir_collection("foo", "bar2"),
                condition: None,
                join_type: JoinType::Inner,
                cache: SchemaCache::new(),
            })
            .into(),
            condition: Expression::ScalarFunction(mir::ScalarFunctionApplication::new(mir::ScalarFunction::Lt,vec![
                    mir::Expression::Reference(Key::collection("bar", 0u16).into()),
                    mir::Expression::Reference(Key::collection("bar2", 0u16).into()),
                ],)),
            cache: SchemaCache::new(),
        })
        .into(),
        condition: Expression::ScalarFunction(mir::ScalarFunctionApplication::new(mir::ScalarFunction::Eq,vec![
                mir::Expression::Reference(Key::collection("bar", 0u16).into()),
                mir::Expression::Literal(mir::LiteralValue::Integer(42)),
            ],)),
        cache: SchemaCache::new(),
    }),
);

test_move_stage!(
    move_filter_above_equijoin,
    expected = Stage::MqlIntrinsic(MqlStage::EquiJoin(EquiJoin {
        join_type: JoinType::Inner,
        source: Box::new(Stage::Filter(Filter {
            source: mir_collection("foo", "bar"),
            condition: Expression::ScalarFunction(ScalarFunctionApplication::new(
                ScalarFunction::Gt,
                vec![
                    *mir_collection_field_access("bar", "y", true),
                    Expression::Literal(LiteralValue::Integer(0)),
                ],
            )),
            cache: SchemaCache::new(),
        })),
        from: mir_collection("foo", "bar2"),
        local_field: Box::new(mir_collection_field_path("bar", vec!["date0"])),
        foreign_field: Box::new(mir_collection_field_path("bar2", vec!["date0"])),
        cache: SchemaCache::new(),
    })),
    expected_changed = true,
    input = Stage::Filter(Filter {
        source: Box::new(Stage::MqlIntrinsic(MqlStage::EquiJoin(EquiJoin {
            join_type: JoinType::Inner,
            source: mir_collection("foo", "bar"),
            from: mir_collection("foo", "bar2"),
            local_field: Box::new(mir_collection_field_path("bar", vec!["date0"])),
            foreign_field: Box::new(mir_collection_field_path("bar2", vec!["date0"])),
            cache: SchemaCache::new(),
        }))),
        condition: Expression::ScalarFunction(ScalarFunctionApplication::new(
            ScalarFunction::Gt,
            vec![
                *mir_collection_field_access("bar", "y", true),
                Expression::Literal(LiteralValue::Integer(0)),
            ],
        )),
        cache: SchemaCache::new(),
    }),
);

test_move_stage_no_op!(
    cannot_move_filter_above_right_side_of_equijoin,
    Stage::Filter(Filter {
        source: Box::new(Stage::MqlIntrinsic(MqlStage::EquiJoin(EquiJoin {
            join_type: JoinType::Inner,
            source: mir_collection("foo", "bar"),
            from: mir_collection("foo", "bar2"),
            local_field: Box::new(mir_collection_field_path("bar", vec!["date0"])),
            foreign_field: Box::new(mir_collection_field_path("bar2", vec!["date0"])),
            cache: SchemaCache::new(),
        }))),
        condition: Expression::ScalarFunction(ScalarFunctionApplication {
            function: ScalarFunction::Gt,
            args: vec![
                *mir_collection_field_access_multi_part("bar2", vec!["x", "a", "b"], false),
                Expression::Literal(LiteralValue::Integer(0)),
            ],
            is_nullable: true,
        }),
        cache: SchemaCache::new(),
    })
);

test_move_stage!(
    move_match_filter_above_equijoin,
    expected = Stage::MqlIntrinsic(MqlStage::EquiJoin(EquiJoin {
        join_type: JoinType::Inner,
        source: Box::new(Stage::MqlIntrinsic(MqlStage::MatchFilter(Box::new(
            MatchFilter {
                source: mir_collection("foo", "bar"),
                condition: MatchQuery::Comparison(MatchLanguageComparison {
                    function: MatchLanguageComparisonOp::Eq,
                    input: Some(mir_collection_field_path("bar", vec!["y"])),
                    arg: LiteralValue::Integer(43),
                    cache: SchemaCache::new(),
                }),
                cache: SchemaCache::new(),
            }
        )))),
        from: mir_collection("foo", "bar2"),
        local_field: Box::new(mir_collection_field_path("bar", vec!["date0"])),
        foreign_field: Box::new(mir_collection_field_path("bar2", vec!["date0"])),
        cache: SchemaCache::new(),
    })),
    expected_changed = true,
    input = Stage::MqlIntrinsic(MqlStage::MatchFilter(Box::new(MatchFilter {
        source: Box::new(Stage::MqlIntrinsic(MqlStage::EquiJoin(EquiJoin {
            join_type: JoinType::Inner,
            source: mir_collection("foo", "bar"),
            from: mir_collection("foo", "bar2"),
            local_field: Box::new(mir_collection_field_path("bar", vec!["date0"])),
            foreign_field: Box::new(mir_collection_field_path("bar2", vec!["date0"])),
            cache: SchemaCache::new(),
        }))),
        condition: MatchQuery::Comparison(MatchLanguageComparison {
            function: MatchLanguageComparisonOp::Eq,
            input: Some(mir_collection_field_path("bar", vec!["y"])),
            arg: LiteralValue::Integer(43),
            cache: SchemaCache::new(),
        }),
        cache: SchemaCache::new(),
    }))),
);

test_move_stage_no_op!(
    cannot_move_match_filter_above_right_side_of_equijoin,
    Stage::MqlIntrinsic(MqlStage::MatchFilter(Box::new(MatchFilter {
        source: Box::new(Stage::MqlIntrinsic(MqlStage::EquiJoin(EquiJoin {
            join_type: JoinType::Inner,
            source: mir_collection("foo", "bar"),
            from: mir_collection("foo", "bar2"),
            local_field: Box::new(mir_collection_field_path("bar", vec!["date0"])),
            foreign_field: Box::new(mir_collection_field_path("bar2", vec!["date0"])),
            cache: SchemaCache::new(),
        }))),
        condition: MatchQuery::Comparison(MatchLanguageComparison {
            function: MatchLanguageComparisonOp::Eq,
            input: Some(mir_collection_field_path("bar2", vec!["x", "a", "b"],)),
            arg: LiteralValue::Double(2.4),
            cache: SchemaCache::new(),
        }),
        cache: SchemaCache::new(),
    })))
);

test_move_stage!(
    move_sort_above_equijoin,
    expected = Stage::MqlIntrinsic(MqlStage::EquiJoin(EquiJoin {
        join_type: JoinType::Inner,
        source: Box::new(Stage::Sort(Sort {
            source: mir_collection("foo", "bar"),
            specs: vec![SortSpecification::Asc(mir_collection_field_path(
                "bar",
                vec!["y"]
            ))],
            cache: SchemaCache::new(),
        })),
        from: mir_collection("foo", "bar2"),
        local_field: Box::new(mir_collection_field_path("bar", vec!["date0"])),
        foreign_field: Box::new(mir_collection_field_path("bar2", vec!["date0"])),
        cache: SchemaCache::new(),
    })),
    expected_changed = true,
    input = Stage::Sort(Sort {
        source: Box::new(Stage::MqlIntrinsic(MqlStage::EquiJoin(EquiJoin {
            join_type: JoinType::Inner,
            source: mir_collection("foo", "bar"),
            from: mir_collection("foo", "bar2"),
            local_field: Box::new(mir_collection_field_path("bar", vec!["date0"])),
            foreign_field: Box::new(mir_collection_field_path("bar2", vec!["date0"])),
            cache: SchemaCache::new(),
        }))),
        specs: vec![SortSpecification::Asc(mir_collection_field_path(
            "bar",
            vec!["y"]
        ))],
        cache: SchemaCache::new(),
    }),
);

test_move_stage_no_op!(
    cannot_move_sort_above_right_side_of_equijoin,
    Stage::Sort(Sort {
        source: Box::new(Stage::MqlIntrinsic(MqlStage::EquiJoin(EquiJoin {
            join_type: JoinType::Inner,
            source: mir_collection("foo", "bar"),
            from: mir_collection("foo", "bar2"),
            local_field: Box::new(mir_collection_field_path("bar", vec!["date0"])),
            foreign_field: Box::new(mir_collection_field_path("bar2", vec!["date0"])),
            cache: SchemaCache::new(),
        }))),
        specs: vec![SortSpecification::Asc(mir_collection_field_path(
            "bar2",
            vec!["x", "a", "b"],
        ))],
        cache: SchemaCache::new(),
    })
);

test_move_stage!(
    move_sort_above_join,
    expected = Stage::Join(Join {
        join_type: JoinType::Inner,
        left: Box::new(Stage::Sort(Sort {
            source: mir_collection("foo", "bar"),
            specs: vec![SortSpecification::Asc(mir_collection_field_path(
                "bar",
                vec!["y"]
            ))],
            cache: SchemaCache::new(),
        })),
        right: mir_collection("foo", "bar2"),
        condition: None,
        cache: SchemaCache::new(),
    }),
    expected_changed = true,
    input = Stage::Sort(Sort {
        source: Box::new(Stage::Join(Join {
            join_type: JoinType::Inner,
            left: mir_collection("foo", "bar"),
            right: mir_collection("foo", "bar2"),
            cache: SchemaCache::new(),
            condition: None,
        })),
        specs: vec![SortSpecification::Asc(mir_collection_field_path(
            "bar",
            vec!["y"]
        ))],
        cache: SchemaCache::new(),
    }),
);

test_move_stage_no_op!(
    cannot_move_sort_above_right_side_of_join,
    Stage::Sort(Sort {
        source: Box::new(Stage::Join(Join {
            join_type: JoinType::Inner,
            left: mir_collection("foo", "bar2"),
            right: mir_collection("foo", "bar"),
            cache: SchemaCache::new(),
            condition: None,
        })),
        specs: vec![SortSpecification::Asc(mir_collection_field_path(
            "bar",
            vec!["y"]
        ))],
        cache: SchemaCache::new(),
    })
);

test_move_stage_no_op!(
    cannot_move_filter_above_lateral_left_join_if_correlated_conditions,
    Stage::MqlIntrinsic(MqlStage::LateralJoin(LateralJoin {
        join_type: JoinType::Left,
        source: mir_collection("foo", "bar"),
        subquery: Box::new(Stage::Filter(Filter {
            source: Box::new(Stage::MqlIntrinsic(MqlStage::EquiJoin(EquiJoin {
                join_type: JoinType::Inner,
                source: mir_collection("foo", "bar2"),
                from: mir_collection("foo", "bar3"),
                local_field: Box::new(mir_collection_field_path("bar2", vec!["x", "a", "b"])),
                foreign_field: Box::new(mir_collection_field_path("bar3", vec!["d"])),
                cache: SchemaCache::new(),
            }))),
            condition: Expression::ScalarFunction(ScalarFunctionApplication {
                function: ScalarFunction::Eq,
                args: vec![
                    *mir_collection_field_access_multi_part("bar2", vec!["x", "a", "b"], false),
                    *mir_collection_field_access("bar", "y", false),
                ],
                is_nullable: false,
            }),
            cache: SchemaCache::new(),
        })),
        cache: SchemaCache::new(),
    }))
);

// The LHS alias "bar" and the "bar" collection that "o" aliases are different datasources, so after
// the Filter moves above the Project its two operands must still have different keys.
test_move_stage!(
    filter_keeps_lateral_join_lhs_distinct_from_collection_with_same_name,
    expected = Stage::MqlIntrinsic(MqlStage::LateralJoin(LateralJoin {
        join_type: JoinType::Left,
        source: mir_project_collection(Some("foo"), "bar", None, None),
        subquery: Box::new(Stage::Project(Project {
            is_add_fields: false,
            source: Box::new(Stage::Filter(Filter {
                source: mir_collection("foo", "bar"),
                condition: Expression::ScalarFunction(ScalarFunctionApplication {
                    function: ScalarFunction::Eq,
                    args: vec![
                        *mir_field_access("bar", "y", true),
                        *mir_collection_field_access("bar", "y", true),
                    ],
                    is_nullable: true,
                }),
                cache: SchemaCache::new(),
            })),
            expression: BindingTuple(map! {
                Key::aliased("o", 0u16) => Expression::Reference(Key::collection("bar", 0u16).into()),
            }),
            cache: SchemaCache::new(),
        })),
        cache: SchemaCache::new(),
    })),
    expected_changed = true,
    input = Stage::MqlIntrinsic(MqlStage::LateralJoin(LateralJoin {
        join_type: JoinType::Left,
        source: mir_project_collection(Some("foo"), "bar", None, None),
        subquery: Box::new(Stage::Filter(Filter {
            source: mir_project_collection(Some("foo"), "bar", Some("o"), None),
            condition: Expression::ScalarFunction(ScalarFunctionApplication {
                function: ScalarFunction::Eq,
                args: vec![
                    *mir_field_access("bar", "y", true),
                    *mir_field_access("o", "y", true),
                ],
                is_nullable: true,
            }),
            cache: SchemaCache::new(),
        })),
        cache: SchemaCache::new(),
    })),
);

test_move_stage!(
    move_filter_above_lateral_inner_join_if_only_left_datasource_is_used,
    expected = Stage::MqlIntrinsic(MqlStage::LateralJoin(LateralJoin {
        join_type: JoinType::Inner,
        source: Box::new(Stage::Filter(Filter {
            source: mir_collection("foo", "bar"),
            condition: Expression::ScalarFunction(ScalarFunctionApplication::new(
                ScalarFunction::Gt,
                vec![
                    *mir_collection_field_access("bar", "y", false),
                    Expression::Literal(LiteralValue::Integer(0)),
                ],
            )),
            cache: SchemaCache::new(),
        })),
        subquery: mir_collection("foo", "bar2"),
        cache: SchemaCache::new(),
    })),
    expected_changed = true,
    input = Stage::Filter(Filter {
        source: Box::new(Stage::MqlIntrinsic(MqlStage::LateralJoin(LateralJoin {
            join_type: JoinType::Inner,
            source: mir_collection("foo", "bar"),
            subquery: mir_collection("foo", "bar2"),
            cache: SchemaCache::new(),
        }))),
        condition: Expression::ScalarFunction(ScalarFunctionApplication::new(
            ScalarFunction::Gt,
            vec![
                *mir_collection_field_access("bar", "y", false),
                Expression::Literal(LiteralValue::Integer(0)),
            ],
        )),
        cache: SchemaCache::new(),
    }),
);

test_move_stage!(
    move_filter_into_lateral_join_subquery_if_only_right_datasource_is_used,
    expected = Stage::MqlIntrinsic(MqlStage::LateralJoin(LateralJoin {
        join_type: JoinType::Inner,
        source: mir_collection("foo", "bar"),
        subquery: Box::new(Stage::Filter(Filter {
            source: mir_collection("foo", "bar2"),
            condition: Expression::ScalarFunction(ScalarFunctionApplication::new(
                ScalarFunction::Gt,
                vec![
                    *mir_collection_field_access_multi_part("bar2", vec!["x", "a", "b"], false),
                    Expression::Literal(LiteralValue::Integer(0)),
                ],
            )),
            cache: SchemaCache::new(),
        })),
        cache: SchemaCache::new(),
    })),
    expected_changed = true,
    input = Stage::Filter(Filter {
        source: Box::new(Stage::MqlIntrinsic(MqlStage::LateralJoin(LateralJoin {
            join_type: JoinType::Inner,
            source: mir_collection("foo", "bar"),
            subquery: mir_collection("foo", "bar2"),
            cache: SchemaCache::new(),
        }))),
        condition: Expression::ScalarFunction(ScalarFunctionApplication::new(
            ScalarFunction::Gt,
            vec![
                *mir_collection_field_access_multi_part("bar2", vec!["x", "a", "b"], false),
                Expression::Literal(LiteralValue::Integer(0)),
            ],
        )),
        cache: SchemaCache::new(),
    }),
);

test_move_stage!(
    move_filter_into_lateral_inner_join_subquery_if_both_datasources_are_used,
    expected = Stage::MqlIntrinsic(MqlStage::LateralJoin(LateralJoin {
        join_type: JoinType::Inner,
        source: mir_collection("foo", "bar"),
        subquery: Box::new(Stage::Filter(Filter {
            source: mir_collection("foo", "bar2"),
            condition: Expression::ScalarFunction(ScalarFunctionApplication::new(
                ScalarFunction::Gt,
                vec![
                    *mir_collection_field_access_multi_part("bar2", vec!["x", "a", "b"], false),
                    *mir_collection_field_access("bar", "y", false),
                ],
            )),
            cache: SchemaCache::new(),
        })),
        cache: SchemaCache::new(),
    })),
    expected_changed = true,
    input = Stage::Filter(Filter {
        source: Box::new(Stage::MqlIntrinsic(MqlStage::LateralJoin(LateralJoin {
            join_type: JoinType::Inner,
            source: mir_collection("foo", "bar"),
            subquery: mir_collection("foo", "bar2"),
            cache: SchemaCache::new(),
        }))),
        condition: Expression::ScalarFunction(ScalarFunctionApplication::new(
            ScalarFunction::Gt,
            vec![
                *mir_collection_field_access_multi_part("bar2", vec!["x", "a", "b"], false),
                *mir_collection_field_access("bar", "y", false),
            ],
        )),
        cache: SchemaCache::new(),
    }),
);

test_move_stage!(
    move_match_filter_above_lateral_inner_join_if_only_left_datasource_is_used,
    expected = Stage::MqlIntrinsic(MqlStage::LateralJoin(LateralJoin {
        join_type: JoinType::Inner,
        source: Box::new(Stage::MqlIntrinsic(MqlStage::MatchFilter(Box::new(
            MatchFilter {
                source: mir_collection("foo", "bar"),
                condition: MatchQuery::Comparison(MatchLanguageComparison {
                    function: MatchLanguageComparisonOp::Eq,
                    input: Some(mir_collection_field_path("bar", vec!["y"])),
                    arg: LiteralValue::Integer(43),
                    cache: SchemaCache::new(),
                }),
                cache: SchemaCache::new(),
            }
        )))),
        subquery: mir_collection("foo", "bar2"),
        cache: SchemaCache::new(),
    })),
    expected_changed = true,
    input = Stage::MqlIntrinsic(MqlStage::MatchFilter(Box::new(MatchFilter {
        source: Box::new(Stage::MqlIntrinsic(MqlStage::LateralJoin(LateralJoin {
            join_type: JoinType::Inner,
            source: mir_collection("foo", "bar"),
            subquery: mir_collection("foo", "bar2"),
            cache: SchemaCache::new(),
        }))),
        condition: MatchQuery::Comparison(MatchLanguageComparison {
            function: MatchLanguageComparisonOp::Eq,
            input: Some(mir_collection_field_path("bar", vec!["y"])),
            arg: LiteralValue::Integer(43),
            cache: SchemaCache::new(),
        }),
        cache: SchemaCache::new(),
    }))),
);

test_move_stage!(
    move_match_filter_into_lateral_inner_join_if_right_datasource_is_used,
    expected = Stage::MqlIntrinsic(MqlStage::LateralJoin(LateralJoin {
        join_type: JoinType::Inner,
        source: mir_collection("foo", "bar"),
        subquery: Box::new(Stage::MqlIntrinsic(MqlStage::MatchFilter(Box::new(
            MatchFilter {
                source: mir_collection("foo", "bar2"),
                condition: MatchQuery::Comparison(MatchLanguageComparison {
                    function: MatchLanguageComparisonOp::Eq,
                    input: Some(mir_collection_field_path("bar2", vec!["x", "a", "b"])),
                    arg: LiteralValue::Integer(101),
                    cache: SchemaCache::new(),
                }),
                cache: SchemaCache::new(),
            }
        )))),
        cache: SchemaCache::new(),
    })),
    expected_changed = true,
    input = Stage::MqlIntrinsic(MqlStage::MatchFilter(Box::new(MatchFilter {
        source: Box::new(Stage::MqlIntrinsic(MqlStage::LateralJoin(LateralJoin {
            join_type: JoinType::Inner,
            source: mir_collection("foo", "bar"),
            subquery: mir_collection("foo", "bar2"),
            cache: SchemaCache::new(),
        }))),
        condition: MatchQuery::Comparison(MatchLanguageComparison {
            function: MatchLanguageComparisonOp::Eq,
            input: Some(mir_collection_field_path("bar2", vec!["x", "a", "b"])),
            arg: LiteralValue::Integer(101),
            cache: SchemaCache::new(),
        }),
        cache: SchemaCache::new(),
    }))),
);

test_move_stage_no_op!(
    match_filter_does_not_move_if_both_datasources_are_used,
    Stage::MqlIntrinsic(MqlStage::MatchFilter(Box::new(MatchFilter {
        source: Box::new(Stage::MqlIntrinsic(MqlStage::LateralJoin(LateralJoin {
            join_type: JoinType::Inner,
            source: mir_collection("foo", "bar"),
            subquery: mir_collection("foo", "bar2"),
            cache: SchemaCache::new(),
        }))),
        condition: MatchQuery::Logical(MatchLanguageLogical {
            op: MatchLanguageLogicalOp::And,
            args: vec![
                MatchQuery::Comparison(MatchLanguageComparison {
                    function: MatchLanguageComparisonOp::Gt,
                    input: Some(mir_collection_field_path("bar2", vec!["x", "a", "b"])),
                    arg: LiteralValue::Integer(24),
                    cache: SchemaCache::new(),
                }),
                MatchQuery::Comparison(MatchLanguageComparison {
                    function: MatchLanguageComparisonOp::Gt,
                    input: Some(mir_collection_field_path("bar", vec!["y"])),
                    arg: LiteralValue::Integer(25),
                    cache: SchemaCache::new(),
                }),
            ],
            cache: SchemaCache::new(),
        }),
        cache: SchemaCache::new(),
    })))
);

// The TPCH Q7 shape, and the passing counterpart to the test above. Q7's WHERE clause contains
//     (n1.n_name = 'UNITED STATES' AND n2.n_name = 'JAPAN')
//  OR (n1.n_name = 'JAPAN'         AND n2.n_name = 'UNITED STATES')
// which rewrite_to_match_language turns into a single MatchFilter using both nation aliases, and
// lower_joins puts an Inner LateralJoin underneath it. Moving that MatchFilter into the `n2`
// subquery would leave the `n1` comparisons addressing a correlated `$$`-variable that native match
// language cannot name, so it must stay above the join.
test_move_stage_no_op!(
    match_filter_over_lateral_inner_join_does_not_move_if_both_datasources_are_used,
    Stage::MqlIntrinsic(MqlStage::MatchFilter(Box::new(MatchFilter {
        source: Box::new(Stage::MqlIntrinsic(MqlStage::LateralJoin(LateralJoin {
            join_type: JoinType::Inner,
            source: mir_collection("tpch", "n1"),
            subquery: mir_collection("tpch", "n2"),
            cache: SchemaCache::new(),
        }))),
        condition: nation_names_match_condition(),
        cache: SchemaCache::new(),
    })))
);

test_move_stage!(
    cannot_move_filter_above_lateral_left_join_if_only_left_datasource_is_used,
    expected = Stage::MqlIntrinsic(MqlStage::LateralJoin(LateralJoin {
        join_type: JoinType::Left,
        source: Box::new(Stage::Filter(Filter {
            source: mir_collection("foo", "bar"),
            condition: Expression::ScalarFunction(ScalarFunctionApplication::new(
                ScalarFunction::Gt,
                vec![
                    *mir_collection_field_access("bar", "y", false),
                    Expression::Literal(LiteralValue::Integer(0)),
                ],
            )),
            cache: SchemaCache::new(),
        })),
        subquery: mir_collection("foo", "bar2"),
        cache: SchemaCache::new(),
    })),
    expected_changed = true,
    input = Stage::Filter(Filter {
        source: Box::new(Stage::MqlIntrinsic(MqlStage::LateralJoin(LateralJoin {
            join_type: JoinType::Left,
            source: mir_collection("foo", "bar"),
            subquery: mir_collection("foo", "bar2"),
            cache: SchemaCache::new(),
        }))),
        condition: Expression::ScalarFunction(ScalarFunctionApplication::new(
            ScalarFunction::Gt,
            vec![
                *mir_collection_field_access("bar", "y", false),
                Expression::Literal(LiteralValue::Integer(0)),
            ],
        )),
        cache: SchemaCache::new(),
    }),
);

test_move_stage!(
    cannot_move_filter_into_lateral_left_join_subquery_if_only_right_datasource_is_used,
    expected = Stage::Filter(Filter {
        source: Box::new(Stage::MqlIntrinsic(MqlStage::LateralJoin(LateralJoin {
            join_type: JoinType::Left,
            source: mir_collection("foo", "bar"),
            subquery: mir_collection("foo", "bar2"),
            cache: SchemaCache::new(),
        }))),
        condition: Expression::ScalarFunction(ScalarFunctionApplication::new(
            ScalarFunction::Gt,
            vec![
                *mir_collection_field_access_multi_part("bar2", vec!["x", "a", "b"], false),
                Expression::Literal(LiteralValue::Integer(0)),
            ],
        )),
        cache: SchemaCache::new(),
    }),
    expected_changed = false,
    input = Stage::Filter(Filter {
        source: Box::new(Stage::MqlIntrinsic(MqlStage::LateralJoin(LateralJoin {
            join_type: JoinType::Left,
            source: mir_collection("foo", "bar"),
            subquery: mir_collection("foo", "bar2"),
            cache: SchemaCache::new(),
        }))),
        condition: Expression::ScalarFunction(ScalarFunctionApplication::new(
            ScalarFunction::Gt,
            vec![
                *mir_collection_field_access_multi_part("bar2", vec!["x", "a", "b"], false),
                Expression::Literal(LiteralValue::Integer(0)),
            ],
        )),
        cache: SchemaCache::new(),
    }),
);

test_move_stage!(
    cannot_move_filter_into_lateral_left_join_subquery_if_both_datasources_are_used,
    expected = Stage::Filter(Filter {
        source: Box::new(Stage::MqlIntrinsic(MqlStage::LateralJoin(LateralJoin {
            join_type: JoinType::Left,
            source: mir_collection("foo", "bar"),
            subquery: mir_collection("foo", "bar2"),
            cache: SchemaCache::new(),
        }))),
        condition: Expression::ScalarFunction(ScalarFunctionApplication::new(
            ScalarFunction::Gt,
            vec![
                *mir_collection_field_access_multi_part("bar2", vec!["x", "a", "b"], false),
                *mir_collection_field_access("bar", "y", false),
            ],
        )),
        cache: SchemaCache::new(),
    }),
    expected_changed = false,
    input = Stage::Filter(Filter {
        source: Box::new(Stage::MqlIntrinsic(MqlStage::LateralJoin(LateralJoin {
            join_type: JoinType::Left,
            source: mir_collection("foo", "bar"),
            subquery: mir_collection("foo", "bar2"),
            cache: SchemaCache::new(),
        }))),
        condition: Expression::ScalarFunction(ScalarFunctionApplication::new(
            ScalarFunction::Gt,
            vec![
                *mir_collection_field_access_multi_part("bar2", vec!["x", "a", "b"], false),
                *mir_collection_field_access("bar", "y", false),
            ],
        )),
        cache: SchemaCache::new(),
    }),
);

test_move_stage!(
    move_match_filter_above_lateral_left_join_if_only_left_datasource_is_used,
    expected = Stage::MqlIntrinsic(MqlStage::LateralJoin(LateralJoin {
        join_type: JoinType::Left,
        source: Box::new(Stage::MqlIntrinsic(MqlStage::MatchFilter(Box::new(
            MatchFilter {
                source: mir_collection("foo", "bar"),
                condition: MatchQuery::Comparison(MatchLanguageComparison {
                    function: MatchLanguageComparisonOp::Eq,
                    input: Some(mir_collection_field_path("bar", vec!["y"])),
                    arg: LiteralValue::Integer(43),
                    cache: SchemaCache::new(),
                }),
                cache: SchemaCache::new(),
            }
        )))),
        subquery: mir_collection("foo", "bar2"),
        cache: SchemaCache::new(),
    })),
    expected_changed = true,
    input = Stage::MqlIntrinsic(MqlStage::MatchFilter(Box::new(MatchFilter {
        source: Box::new(Stage::MqlIntrinsic(MqlStage::LateralJoin(LateralJoin {
            join_type: JoinType::Left,
            source: mir_collection("foo", "bar"),
            subquery: mir_collection("foo", "bar2"),
            cache: SchemaCache::new(),
        }))),
        condition: MatchQuery::Comparison(MatchLanguageComparison {
            function: MatchLanguageComparisonOp::Eq,
            input: Some(mir_collection_field_path("bar", vec!["y"])),
            arg: LiteralValue::Integer(43),
            cache: SchemaCache::new(),
        }),
        cache: SchemaCache::new(),
    }))),
);

test_move_stage!(
    cannot_move_match_filter_into_lateral_left_join_if_right_datasource_is_used,
    expected = Stage::MqlIntrinsic(MqlStage::MatchFilter(Box::new(MatchFilter {
        source: Box::new(Stage::MqlIntrinsic(MqlStage::LateralJoin(LateralJoin {
            join_type: JoinType::Left,
            source: mir_collection("foo", "bar"),
            subquery: mir_collection("foo", "bar2"),
            cache: SchemaCache::new(),
        }))),
        condition: MatchQuery::Comparison(MatchLanguageComparison {
            function: MatchLanguageComparisonOp::Eq,
            input: Some(mir_collection_field_path("bar2", vec!["x", "a", "b"])),
            arg: LiteralValue::Integer(101),
            cache: SchemaCache::new(),
        }),
        cache: SchemaCache::new(),
    }))),
    expected_changed = false,
    input = Stage::MqlIntrinsic(MqlStage::MatchFilter(Box::new(MatchFilter {
        source: Box::new(Stage::MqlIntrinsic(MqlStage::LateralJoin(LateralJoin {
            join_type: JoinType::Left,
            source: mir_collection("foo", "bar"),
            subquery: mir_collection("foo", "bar2"),
            cache: SchemaCache::new(),
        }))),
        condition: MatchQuery::Comparison(MatchLanguageComparison {
            function: MatchLanguageComparisonOp::Eq,
            input: Some(mir_collection_field_path("bar2", vec!["x", "a", "b"])),
            arg: LiteralValue::Integer(101),
            cache: SchemaCache::new(),
        }),
        cache: SchemaCache::new(),
    }))),
);

test_move_stage!(
    cannot_move_match_filter_into_lateral_left_join_subquery_if_both_datasources_are_used,
    expected = Stage::MqlIntrinsic(MqlStage::MatchFilter(Box::new(MatchFilter {
        source: Box::new(Stage::MqlIntrinsic(MqlStage::LateralJoin(LateralJoin {
            join_type: JoinType::Left,
            source: mir_collection("foo", "bar"),
            subquery: mir_collection("foo", "bar2"),
            cache: SchemaCache::new(),
        }))),
        condition: MatchQuery::Logical(MatchLanguageLogical {
            op: MatchLanguageLogicalOp::And,
            args: vec![
                MatchQuery::Comparison(MatchLanguageComparison {
                    function: MatchLanguageComparisonOp::Gt,
                    input: Some(mir_collection_field_path("bar2", vec!["x", "a", "b"])),
                    arg: LiteralValue::Integer(24),
                    cache: SchemaCache::new(),
                }),
                MatchQuery::Comparison(MatchLanguageComparison {
                    function: MatchLanguageComparisonOp::Gt,
                    input: Some(mir_collection_field_path("bar", vec!["y"])),
                    arg: LiteralValue::Integer(25),
                    cache: SchemaCache::new(),
                }),
            ],
            cache: SchemaCache::new(),
        }),
        cache: SchemaCache::new(),
    }))),
    expected_changed = false,
    input = Stage::MqlIntrinsic(MqlStage::MatchFilter(Box::new(MatchFilter {
        source: Box::new(Stage::MqlIntrinsic(MqlStage::LateralJoin(LateralJoin {
            join_type: JoinType::Left,
            source: mir_collection("foo", "bar"),
            subquery: mir_collection("foo", "bar2"),
            cache: SchemaCache::new(),
        }))),
        condition: MatchQuery::Logical(MatchLanguageLogical {
            op: MatchLanguageLogicalOp::And,
            args: vec![
                MatchQuery::Comparison(MatchLanguageComparison {
                    function: MatchLanguageComparisonOp::Gt,
                    input: Some(mir_collection_field_path("bar2", vec!["x", "a", "b"])),
                    arg: LiteralValue::Integer(24),
                    cache: SchemaCache::new(),
                }),
                MatchQuery::Comparison(MatchLanguageComparison {
                    function: MatchLanguageComparisonOp::Gt,
                    input: Some(mir_collection_field_path("bar", vec!["y"])),
                    arg: LiteralValue::Integer(25),
                    cache: SchemaCache::new(),
                }),
            ],
            cache: SchemaCache::new(),
        }),
        cache: SchemaCache::new(),
    }))),
);

test_move_stage!(
    move_later_filter_above_unwind_that_prohibits_movement_of_earlier_filter,
    expected = Stage::Filter(Filter {
        source: Stage::Unwind(Unwind {
            source: Stage::Project(Project {
                            is_add_fields: false,
                source: Stage::Filter(Filter {
                    source: mir_collection("foo", "bar"),
                    condition: Expression::ScalarFunction(
                        mir::ScalarFunctionApplication::new(mir::ScalarFunction::Lt,vec![
                                mir::Expression::Literal(mir::LiteralValue::Integer(41)),
                                mir::Expression::Literal(mir::LiteralValue::Integer(42)),
                            ],)
                    ),
                    cache: SchemaCache::new(),
                }).into(),
                expression: BindingTuple(map! {
                    Key::aliased("bar", 0u16) => mir::Expression::Document(
                        unchecked_unique_linked_hash_map! {
                            "x".to_string() => mir::Expression::Literal(mir::LiteralValue::Integer(42)),
                        }.into()
                    ),
                }),
                cache: SchemaCache::new(),
            }).into(),
            path: mir_field_path("__bot__", vec!["x"]),
            index: None,
            outer: false,
            cache: SchemaCache::new(),
            is_prefiltered: false,
        })
        .into(),
        condition: Expression::ScalarFunction(
            mir::ScalarFunctionApplication {
                function: mir::ScalarFunction::Lt,
                args: vec![
                    *mir_field_access("__bot__", "x", true),
                    mir::Expression::Literal(mir::LiteralValue::Integer(42)),
                ],
                is_nullable: true,
            }
        ),
        cache: SchemaCache::new(),
    }),
    expected_changed = true,
    input = Stage::Filter(Filter {
        source: Stage::Filter(Filter {
            source: Stage::Unwind(Unwind {
                source: Stage::Project(Project {
                            is_add_fields: false,
                    source: mir_collection("foo", "bar"),
                    expression: BindingTuple(map! {
                        Key::aliased("bar", 0u16) => mir::Expression::Document(
                            unchecked_unique_linked_hash_map! {
                                "x".to_string() => mir::Expression::Literal(mir::LiteralValue::Integer(42)),
                            }.into()
                        ),
                    }),
                    cache: SchemaCache::new(),
                }).into(),
                path: mir_field_path("__bot__", vec!["x"]),
                index: None,
                outer: false,
                cache: SchemaCache::new(),
                is_prefiltered: false,
            })
            .into(),
            condition: Expression::ScalarFunction(
                mir::ScalarFunctionApplication {
                    function: mir::ScalarFunction::Lt,
                    args: vec![
                        *mir_field_access("__bot__", "x", true),
                        mir::Expression::Literal(mir::LiteralValue::Integer(42)),
                    ],
                    is_nullable: true,
                }
            ),
            cache: SchemaCache::new(),
        }).into(),
        condition: Expression::ScalarFunction(
            mir::ScalarFunctionApplication::new(mir::ScalarFunction::Lt,vec![
                    mir::Expression::Literal(mir::LiteralValue::Integer(41)),
                    mir::Expression::Literal(mir::LiteralValue::Integer(42)),
                ],)
        ),
        cache: SchemaCache::new(),
    }),
);

test_move_stage!(
    filter_with_subquery_does_not_move_to_start_of_pipeline,
    expected = Stage::Project(Project {
        is_add_fields: false,
        source: Stage::Filter(Filter {
            source: Stage::Project(Project {
                is_add_fields: false,
                source: mir_collection("db", "foo"),
                expression: BindingTuple(map! {
                    Key::bot(0) => Document(
                        unchecked_unique_linked_hash_map! {
                            "a".to_string() => *mir_field_access("__bot__", "x", false),
                        }.into()
                    )
                }),
                cache: SchemaCache::new(),
            })
            .into(),
            condition: Subquery(SubqueryExpr {
                output_expr: Box::from(FieldAccess(FieldAccess {
                    expr: Box::from(Document(DocumentExpr {
                        document: unchecked_unique_linked_hash_map! {
                            "b".to_string() => *mir_field_access("__bot__", "a", false),
                        }
                    })),
                    field: "y".to_string(),
                    is_nullable: true,
                })),
                subquery: Box::new(Stage::Filter(Filter {
                    source: mir_collection("db", "bar"),
                    condition: Expression::ScalarFunction(ScalarFunctionApplication {
                        function: ScalarFunction::Eq,
                        args: vec![
                            FieldAccess(FieldAccess {
                                expr: Box::from(Document(DocumentExpr {
                                    document: unchecked_unique_linked_hash_map! {
                                        "b".to_string() => *mir_field_access("__bot__", "a", false),
                                    }
                                })),
                                field: "z".to_string(),
                                is_nullable: false,
                            }),
                            Literal(Integer(5)),
                        ],
                        is_nullable: false,
                    }),
                    cache: SchemaCache::new(),
                })),
                is_nullable: true,
            }),
            cache: SchemaCache::new(),
        })
        .into(),
        expression: BindingTuple(map! {
            Key::bot(0) => Document(
                unchecked_unique_linked_hash_map! {
                    "b".to_string() => *mir_field_access("__bot__", "a", false),
                }.into()
            )
        }),
        cache: SchemaCache::new(),
    }),
    expected_changed = true,
    input = Stage::Filter(Filter {
        source: Stage::Project(Project {
            is_add_fields: false,
            source: Stage::Project(Project {
                is_add_fields: false,
                source: mir_collection("db", "foo"),
                expression: BindingTuple(map! {
                    Key::bot(0) => Document(
                        unchecked_unique_linked_hash_map! {
                            "a".to_string() => *mir_field_access("__bot__", "x", false),
                        }.into()
                    )
                }),
                cache: SchemaCache::new(),
            })
            .into(),
            expression: BindingTuple(map! {
                Key::bot(0) => Document(
                    unchecked_unique_linked_hash_map! {
                        "b".to_string() => *mir_field_access("__bot__", "a", false),
                    }.into()
                )
            }),
            cache: SchemaCache::new(),
        })
        .into(),
        condition: Subquery(SubqueryExpr {
            output_expr: mir_field_access("__bot__", "y", true),
            subquery: Box::new(Stage::Filter(Filter {
                source: mir_collection("db", "bar"),
                condition: Expression::ScalarFunction(ScalarFunctionApplication {
                    function: ScalarFunction::Eq,
                    args: vec![
                        *mir_field_access("__bot__", "z", false),
                        Literal(Integer(5)),
                    ],
                    is_nullable: false,
                }),
                cache: SchemaCache::new(),
            })),
            is_nullable: true,
        }),
        cache: SchemaCache::new(),
    }),
);

test_move_stage!(
    subquery_filter_with_field_existence_and_comparison_does_not_move_to_start,
    expected = Stage::Filter(Filter {
        source: mir_project_collection(None, "nullable_fields", None, None),
        condition: Expression::ScalarFunction(ScalarFunctionApplication {
            function: ScalarFunction::And,
            args: vec![
                Expression::SubqueryComparison(SubqueryComparison {
                    operator: SubqueryComparisonOp::Eq,
                    modifier: SubqueryModifier::Any,
                    argument: mir_field_access("nullable_fields", "b", true),
                    subquery_expr: SubqueryExpr {
                        output_expr: mir_field_access("__bot__", "b", false),
                        subquery: Box::new(Stage::Project(Project {
                            is_add_fields: false,
                            source: Box::new(Stage::Filter(Filter {
                                source: mir_collection("test_db", "non_nullable_fields"),
                                condition: Expression::ScalarFunction(ScalarFunctionApplication {
                                    function: ScalarFunction::Lt,
                                    args: vec![
                                        *mir_field_access("non_nullable_fields", "a", false),
                                        Expression::Literal(LiteralValue::Integer(300)),
                                    ],
                                    is_nullable: false,
                                }),
                                cache: SchemaCache::new(),
                            })),
                            expression: BindingTuple(map! {
                                Key::bot(1) => Expression::Document(DocumentExpr {
                                    document: unchecked_unique_linked_hash_map! {
                                        "b".to_string() => *mir_field_access("non_nullable_fields", "b", false),
                                    }
                                }),
                            }),
                            cache: SchemaCache::new(),
                        })),
                        is_nullable: true,
                    },
                    is_nullable: true,
                }),
                Expression::MqlIntrinsicFieldExistence(FieldAccess {
                    expr: Box::new(Expression::Reference(ReferenceExpr {
                        key: Key::aliased("nullable_fields", 0),
                    })),
                    field: "a".to_string(),
                    is_nullable: true,
                }),
                Expression::ScalarFunction(ScalarFunctionApplication {
                    function: ScalarFunction::Gt,
                    args: vec![
                        *mir_field_access("nullable_fields", "a", false),
                        Expression::Literal(LiteralValue::Integer(100)),
                    ],
                    is_nullable: false,
                }),
            ],
            is_nullable: true,
        }),
        cache: SchemaCache::new(),
    }),
    expected_changed = false,
    input = Stage::Filter(Filter {
        source: mir_project_collection(None, "nullable_fields", None, None),
        condition: Expression::ScalarFunction(ScalarFunctionApplication {
            function: ScalarFunction::And,
            args: vec![
                Expression::SubqueryComparison(SubqueryComparison {
                    operator: SubqueryComparisonOp::Eq,
                    modifier: SubqueryModifier::Any,
                    argument: mir_field_access("nullable_fields", "b", true),
                    subquery_expr: SubqueryExpr {
                        output_expr: mir_field_access("__bot__", "b", false),
                        subquery: Box::new(Stage::Project(Project {
                            is_add_fields: false,
                            source: Box::new(Stage::Filter(Filter {
                                source: mir_collection("test_db", "non_nullable_fields"),
                                condition: Expression::ScalarFunction(ScalarFunctionApplication {
                                    function: ScalarFunction::Lt,
                                    args: vec![
                                        *mir_field_access("non_nullable_fields", "a", false),
                                        Expression::Literal(LiteralValue::Integer(300)),
                                    ],
                                    is_nullable: false,
                                }),
                                cache: SchemaCache::new(),
                            })),
                            expression: BindingTuple(map! {
                                Key::bot(1) => Expression::Document(DocumentExpr {
                                    document: unchecked_unique_linked_hash_map! {
                                        "b".to_string() => *mir_field_access("non_nullable_fields", "b", false),
                                    }
                                }),
                            }),
                            cache: SchemaCache::new(),
                        })),
                        is_nullable: true,
                    },
                    is_nullable: true,
                }),
                Expression::MqlIntrinsicFieldExistence(FieldAccess {
                    expr: Box::new(Expression::Reference(ReferenceExpr {
                        key: Key::aliased("nullable_fields", 0),
                    })),
                    field: "a".to_string(),
                    is_nullable: true,
                }),
                Expression::ScalarFunction(ScalarFunctionApplication {
                    function: ScalarFunction::Gt,
                    args: vec![
                        *mir_field_access("nullable_fields", "a", false),
                        Expression::Literal(LiteralValue::Integer(100)),
                    ],
                    is_nullable: false,
                }),
            ],
            is_nullable: true,
        }),
        cache: SchemaCache::new(),
    }),
);

test_move_stage!(
    move_match_filter_above_unwind_when_field_not_opaque,
    expected = Stage::Unwind(Unwind {
        source: Stage::MqlIntrinsic(MqlStage::MatchFilter(Box::new(MatchFilter {
            source: mir_collection("foo", "bar"),
            condition: MatchQuery::Comparison(MatchLanguageComparison {
                function: MatchLanguageComparisonOp::Eq,
                input: Some(mir_field_path("bar", vec!["z"])),
                arg: LiteralValue::Integer(1),
                cache: SchemaCache::new(),
            }),
            cache: SchemaCache::new(),
        })))
        .into(),
        path: mir_field_path("bar", vec!["y"]),
        index: None,
        outer: false,
        cache: SchemaCache::new(),
        is_prefiltered: false,
    }),
    expected_changed = true,
    input = Stage::MqlIntrinsic(MqlStage::MatchFilter(Box::new(MatchFilter {
        source: Stage::Unwind(Unwind {
            source: mir_collection("foo", "bar"),
            path: mir_field_path("bar", vec!["y"]),
            index: None,
            outer: false,
            cache: SchemaCache::new(),
            is_prefiltered: false,
        })
        .into(),
        condition: MatchQuery::Comparison(MatchLanguageComparison {
            function: MatchLanguageComparisonOp::Eq,
            input: Some(mir_field_path("bar", vec!["z"])),
            arg: LiteralValue::Integer(1),
            cache: SchemaCache::new(),
        }),
        cache: SchemaCache::new(),
    }))),
);

test_move_stage_no_op!(
    match_filter_does_not_move_above_unwind_when_field_is_opaque,
    Stage::MqlIntrinsic(MqlStage::MatchFilter(Box::new(MatchFilter {
        source: Stage::Unwind(Unwind {
            source: mir_collection("foo", "bar"),
            path: mir_field_path("bar", vec!["y"]),
            index: None,
            outer: false,
            cache: SchemaCache::new(),
            is_prefiltered: false,
        })
        .into(),
        condition: MatchQuery::Comparison(MatchLanguageComparison {
            function: MatchLanguageComparisonOp::Eq,
            input: Some(mir_field_path("bar", vec!["y"])),
            arg: LiteralValue::Integer(1),
            cache: SchemaCache::new(),
        }),
        cache: SchemaCache::new(),
    })))
);

test_move_stage_no_op!(
    sort_does_not_move_above_unwind,
    Stage::Sort(Sort {
        source: Stage::Unwind(Unwind {
            source: mir_collection("foo", "bar"),
            path: mir_field_path("bar", vec!["y"]),
            index: None,
            outer: false,
            cache: SchemaCache::new(),
            is_prefiltered: false,
        })
        .into(),
        specs: vec![SortSpecification::Asc(mir_field_path("bar", vec!["z"]))],
        cache: SchemaCache::new(),
    })
);

// A stage's cached schema names its source's datasources. After moving below an aliasing Project,
// the stage sits on the bare Collection, so a stale cache would still name the alias.
#[test]
fn moved_stage_schema_is_recomputed_below_project() {
    use crate::{
        mir::{
            Expression, Filter, LiteralValue, Project, ScalarFunction, ScalarFunctionApplication,
            Stage,
            binding_tuple::Key,
            optimizer::stage_movement::StageMovementOptimizer,
            schema::{CachedSchema, SchemaCache, SchemaCheckingMode, SchemaInferenceState},
        },
        schema::SchemaEnvironment,
        util::{mir_field_access, mir_project_collection},
    };

    let input = Stage::Filter(Filter {
        source: mir_project_collection(Some("foo"), "bar", Some("o"), None),
        condition: Expression::ScalarFunction(ScalarFunctionApplication {
            function: ScalarFunction::Eq,
            args: vec![
                *mir_field_access("o", "y", true),
                Expression::Literal(LiteralValue::Integer(1)),
            ],
            is_nullable: true,
        }),
        cache: SchemaCache::new(),
    });
    let state = SchemaInferenceState::new(
        0,
        SchemaEnvironment::new(),
        &CATALOG,
        map! {},
        SchemaCheckingMode::Relaxed,
    );
    // Populate the caches the way the optimizer pipeline does before stage movement runs.
    input.schema(&state).unwrap();

    let (actual, changed) = StageMovementOptimizer::move_stages(input, &state);
    assert!(changed);
    let Stage::Project(Project { source: moved, .. }) = actual else {
        panic!("expected the Filter to move below the Project, got {actual:?}");
    };

    let schema_env = moved.schema(&state).unwrap().schema_env;
    assert!(schema_env.contains_key(&Key::collection("bar", 0)));
    assert!(!schema_env.contains_key(&Key::aliased("o", 0)));
}
