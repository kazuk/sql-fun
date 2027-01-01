use crate::{
    catalog_objects::Operator,
    context::{FrozenBaseContext, ParseContext as _},
    test_helpers::schema_layer,
};

use crate::{
    context::SchemaFileContext,
    sem::{
        BinaryOperatorDefinition, OperatorKind, PgBuiltInType, TypeReference,
        UnaryOperatorDefinition,
    },
    test_helpers::TestParseContext,
};
use std::path::Path;

pub(crate) fn operator_layer(
    has_left: bool,
    has_right: bool,
) -> (FrozenBaseContext, FrozenBaseContext) {
    let root = TestParseContext::default().freeze();
    let mut parent = schema_layer(Path::new("parent.sql"), &root);
    register(
        &mut parent,
        "+",
        has_left,
        has_right,
        &PgBuiltInType::int4(),
    );
    register(
        &mut parent,
        "-",
        has_left,
        has_right,
        &PgBuiltInType::int4(),
    );
    let parent = parent.freeze();
    let mut child = schema_layer(Path::new("child.sql"), &parent);
    register(&mut child, "+", has_left, has_right, &PgBuiltInType::int8());
    (parent, child.freeze())
}

fn register(
    context: &mut SchemaFileContext,
    name: &str,
    left: bool,
    right: bool,
    result: &TypeReference,
) {
    let argument = PgBuiltInType::int4();
    if left && right {
        let overload = BinaryOperatorDefinition::new(&argument, &argument, result, true);
        context.set_test_operator(name, Operator::binary(&[overload]));
    } else if left {
        let overload = UnaryOperatorDefinition::new(&argument, result, true);
        context.set_test_operator(name, Operator::left_unary(&[overload]));
    } else {
        let overload = UnaryOperatorDefinition::new(&argument, result, true);
        context.set_test_operator(name, Operator::right_unary(&[overload]));
    }
}

pub(crate) fn assert_returns(operator: &Operator, expected: &TypeReference) {
    fn single<T: Clone>(entries: Option<Vec<T>>) -> T {
        let Some(entries) = entries else {
            panic!("expected one overload")
        };
        let [entry] = entries.as_slice() else {
            panic!("expected one overload")
        };
        entry.clone()
    }
    let result = match operator.kind() {
        OperatorKind::Binary => single(operator.test_binary_declarations())
            .get_return_type()
            .clone(),
        OperatorKind::LeftUnary => single(operator.test_left_unary_declarations())
            .get_return_type()
            .clone(),
        OperatorKind::RightUnary => single(operator.test_right_unary_declarations())
            .get_return_type()
            .clone(),
    };
    assert_eq!(&result, expected);
}
