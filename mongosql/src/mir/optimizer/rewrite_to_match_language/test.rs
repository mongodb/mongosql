use std::str::FromStr;

use crate::{
    SchemaCheckingMode,
    catalog::Catalog,
    map,
    mir::{
        optimizer::{Optimizer, rewrite_to_match_language::MatchLanguageRewriter},
        schema::{SchemaCache, SchemaInferenceState},
        *,
    },
    schema::{Atomic, Document, Schema, SchemaEnvironment},
    set, unchecked_unique_linked_hash_map,
    util::{mir_collection, mir_field_access, mir_field_access_multi_part, mir_field_path},
};
use agg_ast::definitions::Namespace;
use lazy_static::lazy_static;

lazy_static! {
    static ref CATALOG: Catalog = Catalog::new(map! {
        Namespace {database: "db".to_string(), collection: "foo".to_string()} => Schema::Document(Document {
            keys: map! {
                "str".to_string() => Schema::Atomic(Atomic::String),
                "pat".to_string() => Schema::Atomic(Atomic::String),
                "int".to_string() => Schema::Atomic(Atomic::Integer),
            },
            required: set! {},
            additional_properties: false,
            ..Default::default()
            }),
    });
}

macro_rules! test_rewrite_to_match_language {
    ($func_name:ident, expected = $expected:expr, expected_changed = $expected_changed:expr, input = $input:expr) => {
        #[test]
        fn $func_name() {
            let input = $input;
            let expected = $expected;

            let state = SchemaInferenceState::new(
                0u16,
                SchemaEnvironment::default(),
                &*CATALOG,
                map! {},
                SchemaCheckingMode::Relaxed,
            );

            let optimizer = &MatchLanguageRewriter;
            let (actual, actual_changed) =
                optimizer.optimize(input, SchemaCheckingMode::Relaxed, &state);
            assert_eq!($expected_changed, actual_changed);
            assert_eq!(expected, actual);
        }
    };
}

macro_rules! test_rewrite_to_match_language_no_op {
    ($func_name:ident, $input:expr) => {
        test_rewrite_to_match_language! { $func_name, expected = $input, expected_changed = false, input = $input }
    };
}

fn singleton_project(expr: Expression) -> Stage {
    Stage::Project(Project {
        is_add_fields: false,
        source: mir_collection("db", "foo"),
        expression: map! {
            ("foo", 0u16).into() => Expression::Document(DocumentExpr {
                document: unchecked_unique_linked_hash_map! {
                    "expr".to_string() => expr,
                },
            }),
        },
        cache: SchemaCache::new(),
    })
}

fn filter_stage(condition: Expression) -> Stage {
    Stage::Filter(Filter {
        source: mir_collection("db", "foo"),
        condition,
        cache: SchemaCache::new(),
    })
}

fn match_filter_stage(condition: MatchQuery) -> Stage {
    Stage::MqlIntrinsic(MqlStage::MatchFilter(Box::new(MatchFilter {
        source: mir_collection("db", "foo"),
        condition,
        cache: SchemaCache::new(),
    })))
}

// The following "helper functions" cannot exist as static variables since
// they all contain SchemaCache which is not thread safe. The amount of
// refactoring required to support these as lazy_static refs outweighs the
// "cost" of having these be functions. Note that since this is test code,
// the cost is inconsequential.
fn valid_is() -> Expression {
    Expression::Is(IsExpr {
        expr: mir_field_access("foo", "str", true),
        target_type: TypeOrMissing::Type(Type::String),
    })
}

fn valid_match_is() -> MatchQuery {
    MatchQuery::Type(MatchLanguageType {
        input: Some(mir_field_path("foo", vec!["str"])),
        target_type: TypeOrMissing::Type(Type::String),
        cache: SchemaCache::new(),
    })
}

fn valid_is_null() -> Expression {
    Expression::Is(IsExpr {
        expr: mir_field_access("foo", "str", true),
        target_type: TypeOrMissing::Type(Type::Null),
    })
}

fn valid_match_is_null() -> MatchQuery {
    MatchQuery::Comparison(MatchLanguageComparison {
        function: MatchLanguageComparisonOp::Eq,
        input: Some(mir_field_path("foo", vec!["str"])),
        arg: LiteralValue::Null,
        cache: SchemaCache::new(),
    })
}

fn invalid_is() -> Expression {
    Expression::Is(IsExpr {
        expr: Box::new(Expression::Literal(LiteralValue::Integer(1))),
        target_type: TypeOrMissing::Type(Type::Int32),
    })
}

fn valid_like() -> Expression {
    Expression::Like(LikeExpr {
        expr: mir_field_access("foo", "str", true),
        pattern: Box::new(Expression::Literal(LiteralValue::String("abc".to_string()))),
        escape: None,
    })
}

fn valid_match_like() -> MatchQuery {
    MatchQuery::Regex(MatchLanguageRegex {
        input: Some(mir_field_path("foo", vec!["str"])),
        regex: "^abc$".to_string(),
        options: "si".to_string(),
        cache: SchemaCache::new(),
    })
}

fn invalid_like_expr() -> Expression {
    Expression::Like(LikeExpr {
        expr: Box::new(Expression::Literal(LiteralValue::String("abc".to_string()))),
        pattern: Box::new(Expression::Literal(LiteralValue::String("abc".to_string()))),
        escape: None,
    })
}

fn invalid_like_pat() -> Expression {
    Expression::Like(LikeExpr {
        expr: mir_field_access("foo", "str", true),
        pattern: mir_field_access("foo", "pat", true),
        escape: None,
    })
}

// A scalar function that cannot be rewritten to match language (arithmetic, not
// a comparison/logical/is/like/in). Used to verify that logical operations and
// NOT stay in $expr language when they contain a non-rewritable element.
fn invalid_expr() -> Expression {
    Expression::ScalarFunction(ScalarFunctionApplication::new(
        ScalarFunction::Add,
        vec![
            *mir_field_access("foo", "int", true),
            *mir_field_access("bar", "int", true),
        ],
    ))
}

test_rewrite_to_match_language_no_op!(only_rewrite_is_in_match, singleton_project(valid_is()));

test_rewrite_to_match_language_no_op!(
    only_rewrite_is_if_expr_is_field_access,
    filter_stage(invalid_is())
);

test_rewrite_to_match_language_no_op!(only_rewrite_like_in_match, singleton_project(valid_like()));

test_rewrite_to_match_language_no_op!(
    only_rewrite_like_if_expr_is_field_access,
    filter_stage(invalid_like_expr())
);

test_rewrite_to_match_language_no_op!(
    only_rewrite_like_if_pattern_is_literal,
    filter_stage(invalid_like_pat())
);

test_rewrite_to_match_language_no_op!(
    cannot_rewrite_conjunction_if_any_element_is_not_rewritable,
    filter_stage(Expression::ScalarFunction(ScalarFunctionApplication::new(
        ScalarFunction::And,
        vec![
            valid_is(),         // rewritable
            invalid_like_pat(), // not rewritable - pattern not constant
        ]
    )))
);

test_rewrite_to_match_language_no_op!(
    cannot_rewrite_conjunction_if_it_contains_invalid_element,
    filter_stage(Expression::ScalarFunction(ScalarFunctionApplication {
        function: ScalarFunction::And,
        args: vec![
            valid_is(),     // rewritable
            valid_like(),   // rewritable
            invalid_expr(), // not rewritable - invalid expression
        ],
        is_nullable: true,
    }))
);

test_rewrite_to_match_language_no_op!(
    cannot_rewrite_disjunction_if_any_element_is_not_rewritable,
    filter_stage(Expression::ScalarFunction(ScalarFunctionApplication::new(
        ScalarFunction::Or,
        vec![
            valid_is(),         // rewritable
            invalid_like_pat(), // not rewritable - pattern not constant
        ]
    )))
);

test_rewrite_to_match_language_no_op!(
    cannot_rewrite_disjunction_if_it_contains_invalid_element,
    filter_stage(Expression::ScalarFunction(ScalarFunctionApplication {
        function: ScalarFunction::Or,
        args: vec![
            valid_is(),     // rewritable
            valid_like(),   // rewritable
            invalid_expr(), // not rewritable - invalid expression
        ],
        is_nullable: true,
    }))
);

test_rewrite_to_match_language!(
    rewrite_valid_is,
    expected = match_filter_stage(valid_match_is()),
    expected_changed = true,
    input = filter_stage(valid_is())
);

test_rewrite_to_match_language!(
    rewrite_valid_is_null,
    expected = match_filter_stage(valid_match_is_null()),
    expected_changed = true,
    input = filter_stage(valid_is_null())
);

test_rewrite_to_match_language!(
    rewrite_valid_like_with_no_escape,
    expected = match_filter_stage(valid_match_like()),
    expected_changed = true,
    input = filter_stage(valid_like())
);

test_rewrite_to_match_language!(
    rewrite_valid_like_with_escape,
    expected = match_filter_stage(MatchQuery::Regex(MatchLanguageRegex {
        input: Some(mir_field_path("foo", vec!["str"])),
        regex: "^a_._.*%$".to_string(),
        options: "si".to_string(),
        cache: SchemaCache::new(),
    })),
    expected_changed = true,
    input = filter_stage(Expression::Like(LikeExpr {
        expr: mir_field_access("foo", "str", true),
        pattern: Box::new(Expression::Literal(LiteralValue::String(
            "a|__|_%|%".to_string()
        ),)),
        escape: Some('|'),
    }))
);

test_rewrite_to_match_language!(
    rewrite_valid_conjunction,
    expected = match_filter_stage(MatchQuery::Logical(MatchLanguageLogical {
        op: MatchLanguageLogicalOp::And,
        args: vec![valid_match_like(), valid_match_is()],
        cache: SchemaCache::new(),
    })),
    expected_changed = true,
    input = filter_stage(Expression::ScalarFunction(ScalarFunctionApplication::new(
        ScalarFunction::And,
        vec![valid_like(), valid_is()],
    )))
);

test_rewrite_to_match_language!(
    rewrite_valid_disjunction,
    expected = match_filter_stage(MatchQuery::Logical(MatchLanguageLogical {
        op: MatchLanguageLogicalOp::Or,
        args: vec![valid_match_like(), valid_match_is()],
        cache: SchemaCache::new(),
    })),
    expected_changed = true,
    input = filter_stage(Expression::ScalarFunction(ScalarFunctionApplication::new(
        ScalarFunction::Or,
        vec![valid_like(), valid_is()],
    )))
);

test_rewrite_to_match_language!(
    rewrite_null,
    expected = match_filter_stage(MatchQuery::False(MatchFalse {
        cache: SchemaCache::new(),
    })),
    expected_changed = true,
    input = filter_stage(Expression::Literal(LiteralValue::Null))
);

test_rewrite_to_match_language!(
    rewrite_undefined,
    expected = match_filter_stage(MatchQuery::False(MatchFalse {
        cache: SchemaCache::new(),
    })),
    expected_changed = true,
    input = filter_stage(Expression::Literal(LiteralValue::Undefined))
);

test_rewrite_to_match_language!(
    rewrite_false_bool,
    expected = match_filter_stage(MatchQuery::False(MatchFalse {
        cache: SchemaCache::new(),
    })),
    expected_changed = true,
    input = filter_stage(Expression::Literal(LiteralValue::Boolean(false)))
);

test_rewrite_to_match_language_no_op!(
    rewrite_true_bool_is_noop,
    filter_stage(Expression::Literal(LiteralValue::Boolean(true)))
);

test_rewrite_to_match_language!(
    rewrite_0_int,
    expected = match_filter_stage(MatchQuery::False(MatchFalse {
        cache: SchemaCache::new(),
    })),
    expected_changed = true,
    input = filter_stage(Expression::Literal(LiteralValue::Integer(0)))
);

test_rewrite_to_match_language_no_op!(
    rewrite_1_int_is_noop,
    filter_stage(Expression::Literal(LiteralValue::Integer(1)))
);

test_rewrite_to_match_language!(
    rewrite_0_long,
    expected = match_filter_stage(MatchQuery::False(MatchFalse {
        cache: SchemaCache::new(),
    })),
    expected_changed = true,
    input = filter_stage(Expression::Literal(LiteralValue::Long(0)))
);

test_rewrite_to_match_language_no_op!(
    rewrite_1_long_is_noop,
    filter_stage(Expression::Literal(LiteralValue::Long(1)))
);

test_rewrite_to_match_language!(
    rewrite_0_double,
    expected = match_filter_stage(MatchQuery::False(MatchFalse {
        cache: SchemaCache::new(),
    })),
    expected_changed = true,
    input = filter_stage(Expression::Literal(LiteralValue::Double(0.0)))
);

test_rewrite_to_match_language_no_op!(
    rewrite_1_double_is_noop,
    filter_stage(Expression::Literal(LiteralValue::Double(1.0)))
);

test_rewrite_to_match_language!(
    rewrite_0_decimal,
    expected = match_filter_stage(MatchQuery::False(MatchFalse {
        cache: SchemaCache::new(),
    })),
    expected_changed = true,
    input = filter_stage(Expression::Literal(LiteralValue::Decimal128(
        bson::Decimal128::from_str("0.0").unwrap()
    )))
);

test_rewrite_to_match_language_no_op!(
    rewrite_1_decimal_is_noop,
    filter_stage(Expression::Literal(LiteralValue::Decimal128(
        bson::Decimal128::from_str("1.0").unwrap()
    )))
);

test_rewrite_to_match_language!(
    rewrite_in_operator_to_match_language,
    expected = match_filter_stage(MatchQuery::In(MatchLanguageIn {
        op: MatchLanguageInOp::In,
        input: mir_field_path("foo", vec!["int"]),
        values: vec![
            LiteralValue::Integer(1),
            LiteralValue::Integer(2),
            LiteralValue::Integer(3),
        ],
        cache: SchemaCache::new(),
    })),
    expected_changed = true,
    input = filter_stage(Expression::ScalarFunction(ScalarFunctionApplication {
        function: ScalarFunction::In,
        args: vec![
            *mir_field_access("foo", "int", true),
            Expression::Array(ArrayExpr {
                array: vec![
                    Expression::Literal(LiteralValue::Integer(1)),
                    Expression::Literal(LiteralValue::Integer(2)),
                    Expression::Literal(LiteralValue::Integer(3)),
                ],
            })
        ],
        is_nullable: false,
    }))
);

test_rewrite_to_match_language!(
    rewrite_not_in_operator_to_match_language,
    expected = match_filter_stage(MatchQuery::In(MatchLanguageIn {
        op: MatchLanguageInOp::NotIn,
        input: mir_field_path("foo", vec!["int"]),
        values: vec![
            LiteralValue::Integer(1),
            LiteralValue::Integer(2),
            LiteralValue::Integer(3),
        ],
        cache: SchemaCache::new(),
    })),
    expected_changed = true,
    input = filter_stage(Expression::ScalarFunction(ScalarFunctionApplication {
        function: ScalarFunction::NotIn,
        args: vec![
            *mir_field_access("foo", "int", true),
            Expression::Array(ArrayExpr {
                array: vec![
                    Expression::Literal(LiteralValue::Integer(1)),
                    Expression::Literal(LiteralValue::Integer(2)),
                    Expression::Literal(LiteralValue::Integer(3)),
                ],
            })
        ],
        is_nullable: false,
    }))
);

test_rewrite_to_match_language_no_op!(
    in_with_non_literal_value_in_tuple_stays_in_expr_language,
    filter_stage(Expression::ScalarFunction(ScalarFunctionApplication {
        function: ScalarFunction::In,
        args: vec![
            *mir_field_access("foo", "int", true),
            Expression::Array(ArrayExpr {
                array: vec![
                    Expression::Literal(LiteralValue::Integer(1)),
                    *mir_field_access("foo", "int", true),
                ],
            })
        ],
        is_nullable: false,
    }))
);

test_rewrite_to_match_language_no_op!(
    in_with_non_field_access_lhs_stays_in_expr_language,
    filter_stage(Expression::ScalarFunction(ScalarFunctionApplication {
        function: ScalarFunction::In,
        args: vec![
            Expression::ScalarFunction(ScalarFunctionApplication {
                function: ScalarFunction::Upper,
                args: vec![*mir_field_access("foo", "str", true)],
                is_nullable: true,
            }),
            Expression::Array(ArrayExpr {
                array: vec![
                    Expression::Literal(LiteralValue::Integer(1)),
                    Expression::Literal(LiteralValue::Integer(2)),
                ],
            })
        ],
        is_nullable: false,
    }))
);

test_rewrite_to_match_language!(
    rewrite_boolean_field_access_to_equal_comparison,
    expected = match_filter_stage(MatchQuery::Comparison(MatchLanguageComparison {
        function: MatchLanguageComparisonOp::Eq,
        input: Some(mir_field_path("foo", vec!["is_active"])),
        arg: LiteralValue::Boolean(true),
        cache: SchemaCache::new(),
    })),
    expected_changed = true,
    input = filter_stage(*mir_field_access("foo", "is_active", true))
);

// NOT over a rewritable leaf (a bare boolean field access). This also pins the
// expected unary shape of NOT: exactly one arg in, exactly one arg out.
test_rewrite_to_match_language!(
    rewrite_not_over_field_access,
    expected = match_filter_stage(MatchQuery::Logical(MatchLanguageLogical {
        op: MatchLanguageLogicalOp::Not,
        args: vec![MatchQuery::Comparison(MatchLanguageComparison {
            function: MatchLanguageComparisonOp::Eq,
            input: Some(mir_field_path("foo", vec!["bool"])),
            arg: LiteralValue::Boolean(true),
            cache: SchemaCache::new(),
        })],
        cache: SchemaCache::new(),
    })),
    expected_changed = true,
    input = filter_stage(Expression::ScalarFunction(ScalarFunctionApplication::new(
        ScalarFunction::Not,
        vec![*mir_field_access("foo", "bool", true)],
    )))
);

// NOT wrapping a nested logical operation.
test_rewrite_to_match_language!(
    rewrite_not_over_conjunction,
    expected = match_filter_stage(MatchQuery::Logical(MatchLanguageLogical {
        op: MatchLanguageLogicalOp::Not,
        args: vec![MatchQuery::Logical(MatchLanguageLogical {
            op: MatchLanguageLogicalOp::And,
            args: vec![valid_match_like(), valid_match_is()],
            cache: SchemaCache::new(),
        })],
        cache: SchemaCache::new(),
    })),
    expected_changed = true,
    input = filter_stage(Expression::ScalarFunction(ScalarFunctionApplication::new(
        ScalarFunction::Not,
        vec![Expression::ScalarFunction(ScalarFunctionApplication::new(
            ScalarFunction::And,
            vec![valid_like(), valid_is()],
        ))],
    )))
);

// Double negation exercises the recursion in rewrite_condition.
test_rewrite_to_match_language!(
    rewrite_nested_not,
    expected = match_filter_stage(MatchQuery::Logical(MatchLanguageLogical {
        op: MatchLanguageLogicalOp::Not,
        args: vec![MatchQuery::Logical(MatchLanguageLogical {
            op: MatchLanguageLogicalOp::Not,
            args: vec![valid_match_is()],
            cache: SchemaCache::new(),
        })],
        cache: SchemaCache::new(),
    })),
    expected_changed = true,
    input = filter_stage(Expression::ScalarFunction(ScalarFunctionApplication::new(
        ScalarFunction::Not,
        vec![Expression::ScalarFunction(ScalarFunctionApplication::new(
            ScalarFunction::Not,
            vec![valid_is()],
        ))],
    )))
);

// The inner expression is not rewritable, so the whole NOT stays in expr language.
test_rewrite_to_match_language_no_op!(
    cannot_rewrite_not_over_invalid_expr,
    filter_stage(Expression::ScalarFunction(ScalarFunctionApplication::new(
        ScalarFunction::Not,
        vec![invalid_expr()],
    )))
);

// A multi-hop boolean field access rewrites to an equality against `true`.
test_rewrite_to_match_language!(
    rewrite_multipart_boolean_field_access,
    expected = match_filter_stage(MatchQuery::Comparison(MatchLanguageComparison {
        function: MatchLanguageComparisonOp::Eq,
        input: Some(mir_field_path("foo", vec!["a", "b"])),
        arg: LiteralValue::Boolean(true),
        cache: SchemaCache::new(),
    })),
    expected_changed = true,
    input = filter_stage(*mir_field_access_multi_part("foo", vec!["a", "b"], true))
);

// A boolean field access composes inside a logical operation.
test_rewrite_to_match_language!(
    rewrite_boolean_field_access_in_conjunction,
    expected = match_filter_stage(MatchQuery::Logical(MatchLanguageLogical {
        op: MatchLanguageLogicalOp::And,
        args: vec![
            MatchQuery::Comparison(MatchLanguageComparison {
                function: MatchLanguageComparisonOp::Eq,
                input: Some(mir_field_path("foo", vec!["int"])),
                arg: LiteralValue::Boolean(true),
                cache: SchemaCache::new(),
            }),
            valid_match_is(),
        ],
        cache: SchemaCache::new(),
    })),
    expected_changed = true,
    input = filter_stage(Expression::ScalarFunction(ScalarFunctionApplication::new(
        ScalarFunction::And,
        vec![*mir_field_access("foo", "int", true), valid_is()],
    )))
);

// NOT is unary; a zero-arg NOT fails the arity guard and stays in expr language.
test_rewrite_to_match_language_no_op!(
    cannot_rewrite_not_with_zero_args,
    filter_stage(Expression::ScalarFunction(ScalarFunctionApplication::new(
        ScalarFunction::Not,
        vec![],
    )))
);

// NOT is unary; a multi-arg NOT fails the arity guard and stays in expr language
// rather than silently dropping the extra operand.
test_rewrite_to_match_language_no_op!(
    cannot_rewrite_not_with_multiple_args,
    filter_stage(Expression::ScalarFunction(ScalarFunctionApplication::new(
        ScalarFunction::Not,
        vec![valid_is(), valid_like()],
    )))
);

// -------------------------------------------------------------------------
// Binary comparison operators
// -------------------------------------------------------------------------

// A binary comparison `<field> <op> <literal>`.
fn comparison(function: ScalarFunction, field_nullable: bool) -> Expression {
    Expression::ScalarFunction(ScalarFunctionApplication::new(
        function,
        vec![
            *mir_field_access("foo", "int", field_nullable),
            Expression::Literal(LiteralValue::Integer(10)),
        ],
    ))
}

// A bare native comparison `{foo.int: {<op>: 10}}`.
fn match_comparison(function: MatchLanguageComparisonOp) -> MatchQuery {
    MatchQuery::Comparison(MatchLanguageComparison {
        function,
        input: Some(mir_field_path("foo", vec!["int"])),
        arg: LiteralValue::Integer(10),
        cache: SchemaCache::new(),
    })
}

// A `<>` comparison guarded by an existence check:
// `{$and: [{foo.int: {$ne: null}}, {foo.int: {$ne: 10}}]}`.
fn guarded_match_ne() -> MatchQuery {
    MatchQuery::Logical(MatchLanguageLogical {
        op: MatchLanguageLogicalOp::And,
        args: vec![
            MatchQuery::Comparison(MatchLanguageComparison {
                function: MatchLanguageComparisonOp::Ne,
                input: Some(mir_field_path("foo", vec!["int"])),
                arg: LiteralValue::Null,
                cache: SchemaCache::new(),
            }),
            match_comparison(MatchLanguageComparisonOp::Ne),
        ],
        cache: SchemaCache::new(),
    })
}

// The ordering operators and `$eq` are type-bracketed in MQL, so they already
// exclude null and missing and are emitted unguarded even over a nullable field.
test_rewrite_to_match_language!(
    rewrite_gt_over_nullable_field,
    expected = match_filter_stage(match_comparison(MatchLanguageComparisonOp::Gt)),
    expected_changed = true,
    input = filter_stage(comparison(ScalarFunction::Gt, true))
);

test_rewrite_to_match_language!(
    rewrite_gte_over_nullable_field,
    expected = match_filter_stage(match_comparison(MatchLanguageComparisonOp::Gte)),
    expected_changed = true,
    input = filter_stage(comparison(ScalarFunction::Gte, true))
);

test_rewrite_to_match_language!(
    rewrite_eq_over_nullable_field,
    expected = match_filter_stage(match_comparison(MatchLanguageComparisonOp::Eq)),
    expected_changed = true,
    input = filter_stage(comparison(ScalarFunction::Eq, true))
);

test_rewrite_to_match_language!(
    rewrite_lt_over_nullable_field,
    expected = match_filter_stage(match_comparison(MatchLanguageComparisonOp::Lt)),
    expected_changed = true,
    input = filter_stage(comparison(ScalarFunction::Lt, true))
);

test_rewrite_to_match_language!(
    rewrite_lte_over_nullable_field,
    expected = match_filter_stage(match_comparison(MatchLanguageComparisonOp::Lte)),
    expected_changed = true,
    input = filter_stage(comparison(ScalarFunction::Lte, true))
);

// `$ne: null` inverts the type bracketing and would otherwise match null and missing,
// so over a nullable field it is wrapped in a `{$gt: null}` existence guard.
test_rewrite_to_match_language!(
    rewrite_neq_over_nullable_field_is_guarded,
    expected = match_filter_stage(guarded_match_ne()),
    expected_changed = true,
    input = filter_stage(comparison(ScalarFunction::Neq, true))
);

// A non-nullable field cannot be null or missing, so no guard is needed.
test_rewrite_to_match_language!(
    rewrite_neq_over_non_nullable_field_is_unguarded,
    expected = match_filter_stage(match_comparison(MatchLanguageComparisonOp::Ne)),
    expected_changed = true,
    input = filter_stage(comparison(ScalarFunction::Neq, false))
);

// The guard is applied to the post-commute operator, so `10 <> foo.int` is
// guarded just like `foo.int <> 10`.
test_rewrite_to_match_language!(
    rewrite_neq_with_literal_on_left_is_guarded,
    expected = match_filter_stage(guarded_match_ne()),
    expected_changed = true,
    input = filter_stage(Expression::ScalarFunction(ScalarFunctionApplication::new(
        ScalarFunction::Neq,
        vec![
            Expression::Literal(LiteralValue::Integer(10)),
            *mir_field_access("foo", "int", true),
        ],
    )))
);

// A NULL literal operand has no faithful match language equivalent — `$eq: null`
// matches null and missing, `$ne: null` matches every present non-null value,
// while SQL evaluates both to UNKNOWN — so these stay in $expr.
test_rewrite_to_match_language_no_op!(
    cannot_rewrite_eq_against_null_literal,
    filter_stage(Expression::ScalarFunction(ScalarFunctionApplication::new(
        ScalarFunction::Eq,
        vec![
            *mir_field_access("foo", "int", true),
            Expression::Literal(LiteralValue::Null),
        ],
    )))
);

test_rewrite_to_match_language_no_op!(
    cannot_rewrite_neq_against_null_literal,
    filter_stage(Expression::ScalarFunction(ScalarFunctionApplication::new(
        ScalarFunction::Neq,
        vec![
            *mir_field_access("foo", "int", true),
            Expression::Literal(LiteralValue::Null),
        ],
    )))
);

test_rewrite_to_match_language_no_op!(
    cannot_rewrite_gte_against_null_literal,
    filter_stage(Expression::ScalarFunction(ScalarFunctionApplication::new(
        ScalarFunction::Gte,
        vec![
            *mir_field_access("foo", "int", true),
            Expression::Literal(LiteralValue::Null),
        ],
    )))
);

test_rewrite_to_match_language_no_op!(
    cannot_rewrite_lte_against_null_literal,
    filter_stage(Expression::ScalarFunction(ScalarFunctionApplication::new(
        ScalarFunction::Lte,
        vec![
            *mir_field_access("foo", "int", true),
            Expression::Literal(LiteralValue::Null),
        ],
    )))
);

test_rewrite_to_match_language_no_op!(
    cannot_rewrite_lt_against_null_literal,
    filter_stage(Expression::ScalarFunction(ScalarFunctionApplication::new(
        ScalarFunction::Lt,
        vec![
            *mir_field_access("foo", "int", true),
            Expression::Literal(LiteralValue::Null),
        ],
    )))
);

test_rewrite_to_match_language_no_op!(
    cannot_rewrite_gt_against_null_literal,
    filter_stage(Expression::ScalarFunction(ScalarFunctionApplication::new(
        ScalarFunction::Gt,
        vec![
            *mir_field_access("foo", "int", true),
            Expression::Literal(LiteralValue::Null),
        ],
    )))
);

// The same rewrite applies over a non-nullable field: for these operators
// nullability does not affect the emitted MatchQuery.
test_rewrite_to_match_language!(
    rewrite_gt_over_non_nullable_field_is_unguarded,
    expected = match_filter_stage(match_comparison(MatchLanguageComparisonOp::Gt)),
    expected_changed = true,
    input = filter_stage(comparison(ScalarFunction::Gt, false))
);

test_rewrite_to_match_language!(
    rewrite_lt_over_non_nullable_field_is_unguarded,
    expected = match_filter_stage(match_comparison(MatchLanguageComparisonOp::Lt)),
    expected_changed = true,
    input = filter_stage(comparison(ScalarFunction::Lt, false))
);

// Literal on the left commutes the operator so the field ends up on the input
// side: `10 < foo.int` becomes `foo.int > 10`.
test_rewrite_to_match_language!(
    rewrite_comparison_commutes_literal_on_left,
    expected = match_filter_stage(match_comparison(MatchLanguageComparisonOp::Gt)),
    expected_changed = true,
    input = filter_stage(Expression::ScalarFunction(ScalarFunctionApplication::new(
        ScalarFunction::Lt,
        vec![
            Expression::Literal(LiteralValue::Integer(10)),
            *mir_field_access("foo", "int", true),
        ],
    )))
);

// Conjunction of two comparisons (`foo.int > 10 AND foo.int < 10`); each branch
// is rewritten independently.
test_rewrite_to_match_language!(
    rewrite_conjunction_of_comparisons,
    expected = match_filter_stage(MatchQuery::Logical(MatchLanguageLogical {
        op: MatchLanguageLogicalOp::And,
        args: vec![
            match_comparison(MatchLanguageComparisonOp::Gt),
            match_comparison(MatchLanguageComparisonOp::Lt),
        ],
        cache: SchemaCache::new(),
    })),
    expected_changed = true,
    input = filter_stage(Expression::ScalarFunction(ScalarFunctionApplication::new(
        ScalarFunction::And,
        vec![
            comparison(ScalarFunction::Gt, true),
            comparison(ScalarFunction::Lt, true),
        ],
    )))
);

// Disjunction of two comparisons (`x > 10 OR y < 10`).
test_rewrite_to_match_language!(
    rewrite_disjunction_of_comparisons,
    expected = match_filter_stage(MatchQuery::Logical(MatchLanguageLogical {
        op: MatchLanguageLogicalOp::Or,
        args: vec![
            match_comparison(MatchLanguageComparisonOp::Gt),
            match_comparison(MatchLanguageComparisonOp::Lt),
        ],
        cache: SchemaCache::new(),
    })),
    expected_changed = true,
    input = filter_stage(Expression::ScalarFunction(ScalarFunctionApplication::new(
        ScalarFunction::Or,
        vec![
            comparison(ScalarFunction::Gt, true),
            comparison(ScalarFunction::Lt, true),
        ],
    )))
);

// NOT over a comparison now rewrites (comparisons are rewritable leaves).
test_rewrite_to_match_language!(
    rewrite_not_over_comparison,
    expected = match_filter_stage(MatchQuery::Logical(MatchLanguageLogical {
        op: MatchLanguageLogicalOp::Not,
        args: vec![match_comparison(MatchLanguageComparisonOp::Gte)],
        cache: SchemaCache::new(),
    })),
    expected_changed = true,
    input = filter_stage(Expression::ScalarFunction(ScalarFunctionApplication::new(
        ScalarFunction::Not,
        vec![comparison(ScalarFunction::Gte, true)],
    )))
);

// A comparison whose non-literal side is a computed expression (not a plain
// field access) cannot map to native match language and stays in $expr.
test_rewrite_to_match_language_no_op!(
    cannot_rewrite_comparison_with_computed_side,
    filter_stage(Expression::ScalarFunction(ScalarFunctionApplication::new(
        ScalarFunction::Gt,
        vec![
            Expression::ScalarFunction(ScalarFunctionApplication::new(
                ScalarFunction::Add,
                vec![
                    *mir_field_access("foo", "int", true),
                    Expression::Literal(LiteralValue::Integer(1)),
                ],
            )),
            Expression::Literal(LiteralValue::Integer(10)),
        ],
    )))
);

// A comparison between two field accesses cannot use native match language.
test_rewrite_to_match_language_no_op!(
    cannot_rewrite_comparison_between_two_fields,
    filter_stage(Expression::ScalarFunction(ScalarFunctionApplication::new(
        ScalarFunction::Gt,
        vec![
            *mir_field_access("foo", "int", true),
            *mir_field_access("foo", "str", true),
        ],
    )))
);

// `Between` is not one of the six rewritable comparison operators.
test_rewrite_to_match_language_no_op!(
    cannot_rewrite_between,
    filter_stage(Expression::ScalarFunction(ScalarFunctionApplication::new(
        ScalarFunction::Between,
        vec![
            *mir_field_access("foo", "int", true),
            Expression::Literal(LiteralValue::Integer(1)),
            Expression::Literal(LiteralValue::Integer(10)),
        ],
    )))
);

// A field whose name starts with `$` and contains `.` (the delimited SQL
// identifier `$a.b`) cannot be addressed by native match language, so the
// comparison stays in $expr where the $getField translation handles it.
test_rewrite_to_match_language_no_op!(
    cannot_rewrite_comparison_over_dollar_dot_field,
    filter_stage(Expression::ScalarFunction(ScalarFunctionApplication::new(
        ScalarFunction::Eq,
        vec![
            *mir_field_access("foo", "$a.b", true),
            Expression::Literal(LiteralValue::Integer(4)),
        ],
    )))
);

// A field name containing an interior `.` reads as a nested path in native
// match language, so it must stay in $expr.
test_rewrite_to_match_language_no_op!(
    cannot_rewrite_comparison_over_dotted_field,
    filter_stage(Expression::ScalarFunction(ScalarFunctionApplication::new(
        ScalarFunction::Eq,
        vec![
            *mir_field_access("foo", "a.b", true),
            Expression::Literal(LiteralValue::Integer(4)),
        ],
    )))
);

// An empty field name cannot be addressed natively, so it stays in $expr.
test_rewrite_to_match_language_no_op!(
    cannot_rewrite_comparison_over_empty_field,
    filter_stage(Expression::ScalarFunction(ScalarFunctionApplication::new(
        ScalarFunction::Eq,
        vec![
            *mir_field_access("foo", "", true),
            Expression::Literal(LiteralValue::Integer(4)),
        ],
    )))
);

// The guard also applies to IS: a `$`/`.` field leaves IS in $expr.
test_rewrite_to_match_language_no_op!(
    cannot_rewrite_is_over_dollar_dot_field,
    filter_stage(Expression::Is(IsExpr {
        expr: mir_field_access("foo", "$a.b", true),
        target_type: TypeOrMissing::Type(Type::String),
    }))
);

// The guard applies to a non-leaf component too: only the nested `$c.d` part
// is un-addressable, but that is enough to keep the whole IN in $expr.
test_rewrite_to_match_language_no_op!(
    cannot_rewrite_in_when_nested_component_is_not_addressable,
    filter_stage(Expression::ScalarFunction(ScalarFunctionApplication {
        function: ScalarFunction::In,
        args: vec![
            *mir_field_access_multi_part("foo", vec!["a", "$c.d"], true),
            Expression::Array(ArrayExpr {
                array: vec![Expression::Literal(LiteralValue::Integer(1))],
            }),
        ],
        is_nullable: false,
    }))
);

mod correlated_fields {
    use crate::{
        SqlOptions, build_catalog_from_catalog_schema, json_schema::Schema, translate_sql,
    };
    use std::collections::BTreeMap;

    const CATALOG: &str = r#"{ "shop": {
        "users": { "bsonType": "object", "additionalProperties": false, "required": ["_id"],
            "properties": { "_id": { "bsonType": "int" }, "name": { "bsonType": "string" },
                "status": { "bsonType": "string" }, "active": { "bsonType": "bool" } } },
        "orders": { "bsonType": "object", "additionalProperties": false, "required": ["_id"],
            "properties": { "_id": { "bsonType": "int" }, "user_id": { "bsonType": "int" },
                "total": { "bsonType": "int" },
                "tags": { "bsonType": "array", "items": { "bsonType": "int" } } } }
    } }"#;

    fn translate(sql: &str) -> Result<String, String> {
        let schema: BTreeMap<String, BTreeMap<String, Schema>> =
            serde_json::from_str(CATALOG).unwrap();
        let catalog = build_catalog_from_catalog_schema(schema).unwrap();
        translate_sql("shop", sql, &catalog, SqlOptions::default())
            .map(|t| t.pipeline.to_string())
            .map_err(|e| e.to_string())
    }

    macro_rules! test_pipeline_contains {
        ($func_name:ident, expected = $expected:expr, sql = $sql:expr) => {
            #[test]
            fn $func_name() {
                let pipeline = translate($sql).unwrap();
                assert!(
                    pipeline.contains($expected),
                    "expected {} in {pipeline}",
                    $expected
                );
            }
        };
    }

    test_pipeline_contains!(
        left_join_on_left_field,
        expected = r#""$$vu_0.status""#,
        sql = "SELECT u._id, o.total FROM users u LEFT JOIN orders o ON u._id = o.user_id AND u.status = 'active'"
    );
    test_pipeline_contains!(
        left_join_on_left_or_right_field,
        expected = r#""$$vu_0.status""#,
        sql = "SELECT u._id, o.total FROM users u LEFT JOIN orders o ON u._id = o.user_id AND (u.status LIKE 'a%' OR o.total > 5)"
    );
    test_pipeline_contains!(
        right_join_on_right_field,
        expected = r#""$$vu_0.status""#,
        sql = "SELECT u._id, o.total FROM orders o RIGHT JOIN users u ON u._id = o.user_id AND u.status IN ('active', 'new')"
    );
    test_pipeline_contains!(
        exists_with_outer_field,
        expected = r#""$$vu_0.status""#,
        sql = "SELECT u._id FROM users u WHERE EXISTS (SELECT * FROM orders o WHERE o.user_id = u._id AND u.status IS NOT NULL)"
    );
    test_pipeline_contains!(
        scalar_subquery_with_outer_field,
        expected = r#""$$vu_0.status""#,
        sql = "SELECT u._id, (SELECT SUM(o.total) FROM orders o WHERE o.user_id = u._id AND u.status <> 'x') AS s FROM users u"
    );
    test_pipeline_contains!(
        in_subquery_with_outer_boolean_field,
        expected = r#""$$vu_0.active""#,
        sql = "SELECT u._id FROM users u WHERE u._id IN (SELECT o.user_id FROM orders o WHERE u.active)"
    );
    test_pipeline_contains!(
        having_on_alias_of_outer_field,
        expected = r#""$$vu_0.status""#,
        sql = "SELECT u._id FROM users u WHERE EXISTS (SELECT s FROM orders o GROUP BY u.status AS s HAVING s = 'active')"
    );

    // Fields of the Filter's own source are still rewritten in every scope.
    test_pipeline_contains!(
        left_join_on_right_field_uses_match_language,
        expected = r#""total": { "$gt": 5 }"#,
        sql = "SELECT u._id, o.total FROM users u LEFT JOIN orders o ON u._id = o.user_id AND o.total > 5"
    );
    test_pipeline_contains!(
        derived_table_in_exists_uses_match_language,
        expected = r#""total": { "$gt": 5 }"#,
        sql = "SELECT u._id FROM users u WHERE EXISTS (SELECT * FROM (SELECT o.user_id AS k, o.total AS t FROM orders o) d WHERE d.k = u._id AND d.t > 5)"
    );
    test_pipeline_contains!(
        having_on_group_alias_uses_match_language,
        expected = r#""status": { "$eq": "active" }"#,
        sql = "SELECT s, COUNT(*) AS n FROM users u GROUP BY u.status AS s HAVING s = 'active'"
    );
}
