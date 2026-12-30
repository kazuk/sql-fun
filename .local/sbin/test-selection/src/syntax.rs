use crate::git::overlaps;
use ::rust_code_analysis::{Node, ParserTrait as _, RustParser};
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

#[derive(Clone, Debug)]
pub struct Unit {
    identity: String,
    kind: String,
    start: usize,
    end: usize,
    test: bool,
    module: Vec<String>,
    cases: Vec<Case>,
    adjacent_test_module: bool,
    ambiguous_association: bool,
    contains_macro: bool,
}

#[derive(Clone, Debug)]
pub struct Case {
    name: String,
    module: Vec<String>,
    start: usize,
    end: usize,
    function_start: usize,
    parameterized: bool,
    variants: Vec<Variant>,
}

#[derive(Clone, Debug)]
pub struct Variant {
    name: String,
    start: usize,
    end: usize,
}

#[derive(Clone, Debug)]
pub struct External {
    name: String,
    scope: Vec<String>,
    test: bool,
    custom_path: bool,
}

#[derive(Default, Clone, Debug)]
pub struct Source {
    units: Vec<Unit>,
    cases: Vec<Case>,
    external: Vec<External>,
    diagnostics: Vec<String>,
    conditions: Vec<String>,
    placement: Vec<String>,
}

impl Unit {
    pub(super) fn source_identity(&self) -> String {
        let mut scope = self.module.clone();
        scope.push(self.identity.clone());
        scope.join("::")
    }
    pub(super) fn missing_case_reason(&self) -> &'static str {
        if self.test {
            "test_case_unresolved"
        } else if self.kind == "function" || self.kind.ends_with("method") {
            if self.adjacent_test_module {
                "adjacent_test_cases_unresolved"
            } else {
                "no_adjacent_test"
            }
        } else {
            "shared_item_impact"
        }
    }
    pub(super) fn kind(&self) -> &str {
        &self.kind
    }
    pub(super) fn start(&self) -> usize {
        self.start
    }
    pub(super) fn end(&self) -> usize {
        self.end
    }
    pub(super) fn is_test(&self) -> bool {
        self.test
    }
    pub(super) fn has_adjacent_test_module(&self) -> bool {
        self.adjacent_test_module
    }
    pub(super) fn has_ambiguous_association(&self) -> bool {
        self.ambiguous_association
    }
    pub(super) fn contains_macro(&self) -> bool {
        self.contains_macro
    }
}

impl Case {
    pub(super) fn source_identity(&self) -> String {
        let mut scope = self.module.clone();
        scope.push(self.name.clone());
        scope.join("::")
    }
    pub(super) fn full_name(&self, prefix: &[String]) -> String {
        let mut scope = prefix.to_vec();
        scope.extend(self.module.clone());
        scope.push(self.name.clone());
        scope.join("::")
    }
    pub(super) fn expected_names(
        &self,
        prefix: &str,
        spans: &[(usize, usize)],
        attribute_only: bool,
    ) -> BTreeSet<String> {
        self.variants
            .iter()
            .enumerate()
            .filter(|(_, variant)| !attribute_only || overlaps(variant.start, variant.end, spans))
            .map(|(index, variant)| {
                format!("{prefix}::case_{}_{name}", index + 1, name = variant.name)
            })
            .collect()
    }
    pub(super) fn name(&self) -> &str {
        &self.name
    }
    pub(super) fn start(&self) -> usize {
        self.start
    }
    pub(super) fn end(&self) -> usize {
        self.end
    }
    pub(super) fn is_parameterized(&self) -> bool {
        self.parameterized
    }
}

impl Variant {
    pub(super) fn name(&self) -> &str {
        &self.name
    }
    pub(super) fn start(&self) -> usize {
        self.start
    }
    pub(super) fn end(&self) -> usize {
        self.end
    }
}

impl External {
    pub(super) fn name(&self) -> &str {
        &self.name
    }
    pub(super) fn directory_under(&self, mut base: PathBuf) -> PathBuf {
        for part in &self.scope {
            base.push(part);
        }
        base
    }
    pub(super) fn module_path(&self, prefix: &[String]) -> Vec<String> {
        let mut path = prefix.to_vec();
        path.extend(self.scope.clone());
        path.push(self.name.clone());
        path
    }
    pub(super) fn is_test(&self) -> bool {
        self.test
    }
    pub(super) fn has_custom_path(&self) -> bool {
        self.custom_path
    }
}

impl Source {
    pub(super) fn unique_function_at(&self, anchor: usize) -> bool {
        self.units
            .iter()
            .filter(|unit| {
                (unit.kind == "function" || unit.kind.ends_with("method"))
                    && unit.start <= anchor
                    && anchor < unit.end
            })
            .count()
            == 1
    }
    pub(super) fn has_cfg_attr(&self) -> bool {
        self.conditions
            .iter()
            .any(|condition| condition.contains("cfg_attr"))
    }
    pub(super) fn changed_variants(&self, spans: &[(usize, usize)]) -> Vec<(&Case, &Variant)> {
        self.cases
            .iter()
            .flat_map(|case| {
                case.variants
                    .iter()
                    .filter(|variant| overlaps(variant.start, variant.end, spans))
                    .map(move |variant| (case, variant))
            })
            .collect()
    }
    pub(super) fn changed_units(&self, spans: &[(usize, usize)]) -> Vec<&Unit> {
        self.units
            .iter()
            .filter(|unit| {
                if !overlaps(unit.start, unit.end, spans) {
                    return false;
                }
                if unit.kind != "impl" {
                    return true;
                }
                !spans
                    .iter()
                    .filter(|(a, b)| *a <= unit.end && *b >= unit.start)
                    .all(|(a, b)| {
                        self.units.iter().any(|other| {
                            other.kind.ends_with("method")
                                && other.start >= unit.start
                                && other.end <= unit.end
                                && other.start <= *a
                                && *b <= other.end
                        })
                    })
            })
            .collect()
    }
    pub(super) fn candidates_for(&self, unit: &Unit) -> Vec<Case> {
        if unit.test {
            self.cases
                .iter()
                .filter(|case| case.name == unit.identity && case.module == unit.module)
                .cloned()
                .collect()
        } else {
            unit.cases.clone()
        }
    }
    pub(super) fn owners_for<'a>(&'a self, unit: &'a Unit) -> Vec<&'a Unit> {
        if !unit.test {
            return vec![unit];
        }
        self.units
            .iter()
            .filter(|owner| {
                !owner.test
                    && !owner.ambiguous_association
                    && owner
                        .cases
                        .iter()
                        .any(|case| case.name == unit.identity && case.module == unit.module)
            })
            .collect()
    }
    pub(super) fn attribute_only_change(&self, unit: &Unit, spans: &[(usize, usize)]) -> bool {
        unit.test
            && self
                .cases
                .iter()
                .filter(|case| case.name == unit.identity && case.module == unit.module)
                .any(|case| {
                    case.parameterized && !spans.iter().any(|(_, end)| *end >= case.function_start)
                })
    }
    pub(super) fn has_changed_variant(&self, unit: &Unit, spans: &[(usize, usize)]) -> bool {
        self.cases
            .iter()
            .filter(|case| case.name == unit.identity && case.module == unit.module)
            .any(|case| {
                case.variants
                    .iter()
                    .any(|variant| overlaps(variant.start, variant.end, spans))
            })
    }
    pub(super) fn covers_span(&self, start: usize, end: usize) -> bool {
        self.units
            .iter()
            .any(|unit| unit.start <= start && end <= unit.end)
    }
    pub(super) fn external_modules(&self) -> &[External] {
        &self.external
    }
    pub(super) fn diagnostics(&self) -> &[String] {
        &self.diagnostics
    }
    pub(super) fn conditions(&self) -> &[String] {
        &self.conditions
    }
    pub(super) fn placement(&self) -> &[String] {
        &self.placement
    }
}

fn contents<'a>(node: Node<'_>, code: &'a [u8]) -> &'a str {
    node.0.utf8_text(code).unwrap_or("")
}

fn field<'a>(node: Node<'_>, key: &str, code: &'a [u8]) -> Option<&'a str> {
    node.0.child_by_field_name(key)?.utf8_text(code).ok()
}

fn bounds(node: Node<'_>) -> (usize, usize) {
    (
        node.0.start_position().row + 1,
        node.0.end_position().row + 1,
    )
}

fn has_test_attr(attrs: &[String]) -> bool {
    attrs.iter().any(|a| {
        let compact: String = a.chars().filter(|c| !c.is_whitespace()).collect();
        compact.starts_with("#[test]")
            || compact.starts_with("#[rstest")
            || compact.starts_with("#[rstest::rstest")
            || compact.starts_with("#[test_case")
    })
}

fn is_test_module(attrs: &[String]) -> bool {
    attrs.iter().any(|a| {
        let compact: String = a.chars().filter(|c| !c.is_whitespace()).collect();
        compact == "#[cfg(test)]"
    })
}

fn children(node: Node<'_>) -> Vec<Node<'_>> {
    node.0
        .named_children(&mut node.0.walk())
        .map(Into::into)
        .collect()
}

fn contains_macro(node: Node<'_>) -> bool {
    if matches!(node.0.kind(), "macro_invocation" | "macro_definition") {
        return true;
    }
    children(node).into_iter().any(contains_macro)
}

fn case(node: Node<'_>, attrs: &[String], code: &[u8], scope: &[String]) -> Option<Case> {
    let (start, end) = bounds(node);
    let start = item_start(node).min(start);
    Some(Case {
        name: field(node, "name", code)?.to_owned(),
        module: scope.to_vec(),
        start,
        end,
        function_start: bounds(node).0,
        parameterized: attrs
            .iter()
            .any(|x| x.contains("rstest") || x.contains("test_case")),
        variants: variants(node, code),
    })
}

fn variants(node: Node<'_>, code: &[u8]) -> Vec<Variant> {
    let mut variants = Vec::new();
    let mut sibling = node.0.prev_named_sibling();
    while let Some(previous) = sibling {
        match previous.kind() {
            "attribute_item" => {
                let text = previous.utf8_text(code).unwrap_or("");
                let compact: String = text.chars().filter(|c| !c.is_whitespace()).collect();
                if let Some(rest) = compact.strip_prefix("#[case::") {
                    let name = rest.split(['(', ']']).next().unwrap_or("");
                    if !name.is_empty() {
                        variants.push(Variant {
                            name: name.into(),
                            start: previous.start_position().row + 1,
                            end: previous.end_position().row + 1,
                        });
                    }
                }
            }
            "line_comment" | "block_comment" => {}
            _ => break,
        }
        sibling = previous.prev_named_sibling();
    }
    variants.reverse();
    variants
}

fn test_cases(node: Node<'_>, code: &[u8], scope: &[String], out: &mut Vec<Case>) {
    let mut attrs = Vec::new();
    for child in children(node) {
        match child.0.kind() {
            "attribute_item" => attrs.push(contents(child, code).to_owned()),
            "line_comment" | "block_comment" => {}
            "function_item" => {
                if has_test_attr(&attrs)
                    && let Some(item) = case(child, &attrs, code, scope)
                {
                    out.push(item);
                }
                attrs.clear();
            }
            "mod_item" => {
                if let (Some(name), Some(body)) = (
                    field(child, "name", code),
                    child.0.child_by_field_name("body"),
                ) {
                    let mut nested = scope.to_vec();
                    nested.push(name.to_owned());
                    test_cases(body.into(), code, &nested, out);
                }
                attrs.clear();
            }
            _ => attrs.clear(),
        }
    }
}

fn contains_direct_test(node: Node<'_>, code: &[u8]) -> bool {
    let mut attrs = Vec::new();
    for child in children(node) {
        match child.0.kind() {
            "attribute_item" => attrs.push(contents(child, code).to_owned()),
            "line_comment" | "block_comment" => {}
            "function_item" => {
                if has_test_attr(&attrs) {
                    return true;
                }
                attrs.clear();
            }
            _ => attrs.clear(),
        }
    }
    false
}

fn item_start(node: Node<'_>) -> usize {
    let mut start = node.0.start_position().row + 1;
    let mut sibling = node.0.prev_named_sibling();
    while let Some(previous) = sibling {
        match previous.kind() {
            "attribute_item" => start = previous.start_position().row + 1,
            "line_comment" | "block_comment" => {}
            _ => break,
        }
        sibling = previous.prev_named_sibling();
    }
    start
}

fn item_attributes(node: Node<'_>, code: &[u8]) -> Vec<String> {
    let mut attributes = Vec::new();
    let mut sibling = node.0.prev_named_sibling();
    while let Some(previous) = sibling {
        match previous.kind() {
            "attribute_item" => attributes.push(previous.utf8_text(code).unwrap_or("").to_owned()),
            "line_comment" | "block_comment" => {}
            _ => break,
        }
        sibling = previous.prev_named_sibling();
    }
    attributes
}

fn record_function(
    child: Node<'_>,
    code: &[u8],
    scope: &[String],
    test: bool,
    attrs: &[String],
    result: &mut Source,
) -> Vec<usize> {
    let (start, end) = bounds(child);
    let name = field(child, "name", code).unwrap_or("<unknown>");
    let is_test = test || has_test_attr(attrs);
    let index = result.units.len();
    result.units.push(Unit {
        identity: name.to_owned(),
        kind: "function".into(),
        start: item_start(child).min(start),
        end,
        test: is_test,
        module: scope.to_vec(),
        cases: Vec::new(),
        adjacent_test_module: false,
        ambiguous_association: false,
        contains_macro: contains_macro(child),
    });
    if has_test_attr(attrs)
        && let Some(c) = case(child, attrs, code, scope)
    {
        result.cases.push(c);
    }
    if let Some(body) = child.0.child_by_field_name("body") {
        let mut nested = scope.to_vec();
        nested.push(name.to_owned());
        walk(body.into(), code, &nested, is_test, result);
    }
    vec![index]
}

fn record_impl(
    child: Node<'_>,
    code: &[u8],
    scope: &[String],
    test: bool,
    result: &mut Source,
) -> Vec<usize> {
    let ty = field(child, "type", code).unwrap_or("<unknown>");
    let trait_name = field(child, "trait", code);
    let label = match trait_name {
        Some(t) => format!("<{ty} as {t}>"),
        None => format!("<{ty}>"),
    };
    let mut methods = Vec::new();
    if let Some(body) = child.0.child_by_field_name("body") {
        for method in children(body.into()) {
            if method.0.kind() != "function_item" {
                continue;
            }
            let name = field(method, "name", code).unwrap_or("<unknown>");
            let method_test = test || is_test_module(&item_attributes(method, code));
            let (_, end) = bounds(method);
            let index = result.units.len();
            result.units.push(Unit {
                identity: format!("{label}::{name}"),
                kind: if trait_name.is_some() {
                    "trait_method"
                } else {
                    "method"
                }
                .into(),
                start: item_start(method),
                end,
                test: method_test,
                module: scope.to_vec(),
                cases: Vec::new(),
                adjacent_test_module: false,
                ambiguous_association: false,
                contains_macro: contains_macro(method),
            });
            methods.push(index);
            if let Some(body) = method.0.child_by_field_name("body") {
                let mut nested = scope.to_vec();
                nested.push(label.clone());
                nested.push(name.to_owned());
                walk(body.into(), code, &nested, method_test, result);
            }
        }
    }
    let (start, end) = bounds(child);
    result.units.push(Unit {
        identity: label,
        kind: "impl".into(),
        start: item_start(child).min(start),
        end,
        test,
        module: scope.to_vec(),
        cases: Vec::new(),
        adjacent_test_module: false,
        ambiguous_association: false,
        contains_macro: false,
    });
    if trait_name.is_none() && methods.len() > 1 {
        for index in &methods {
            result.units[*index].ambiguous_association = true;
        }
    }
    methods
}

fn record_module(
    child: Node<'_>,
    code: &[u8],
    scope: &[String],
    test: bool,
    attrs: &[String],
    previous: &[usize],
    result: &mut Source,
) {
    let name = field(child, "name", code).unwrap_or("<unknown>");
    let mut nested = scope.to_vec();
    nested.push(name.to_owned());
    let test_mod = test || is_test_module(attrs);
    if let Some(body) = child.0.child_by_field_name("body") {
        let mut visible_cases = Vec::new();
        test_cases(body.into(), code, &nested, &mut visible_cases);
        if !test && !is_test_module(attrs) && contains_direct_test(body.into(), code) {
            result.placement.push(format!(
                "{}: test module {name} has no explicit cfg(test) guard",
                bounds(child).0
            ));
        }
        if test_mod {
            let cases = visible_cases;
            for index in previous {
                result.units[*index].adjacent_test_module = true;
                result.units[*index].cases.extend(cases.clone());
            }
        }
        walk(body.into(), code, &nested, test_mod, result);
    } else {
        result.external.push(External {
            name: name.into(),
            scope: scope.to_vec(),
            test: test_mod,
            custom_path: attrs.iter().any(|a| a.contains("path")),
        });
    }
}

fn record_shared(child: Node<'_>, code: &[u8], scope: &[String], test: bool, result: &mut Source) {
    let kind = child.0.kind();
    let (start, end) = bounds(child);
    let name = field(child, "name", code).unwrap_or(kind);
    result.units.push(Unit {
        identity: name.into(),
        kind: kind.into(),
        start: item_start(child).min(start),
        end,
        test,
        module: scope.to_vec(),
        cases: Vec::new(),
        adjacent_test_module: false,
        ambiguous_association: false,
        contains_macro: contains_macro(child),
    });
}

fn walk(node: Node<'_>, code: &[u8], scope: &[String], test: bool, result: &mut Source) {
    let mut attrs = Vec::new();
    let mut previous: Vec<usize> = Vec::new();
    for child in children(node) {
        let kind = child.0.kind();
        if kind == "attribute_item" {
            attrs.push(contents(child, code).to_owned());
            continue;
        }
        if kind == "line_comment" || kind == "block_comment" {
            continue;
        }
        let item_test = test || is_test_module(&attrs);
        match kind {
            "function_item" => {
                previous = record_function(child, code, scope, item_test, &attrs, result)
            }
            "impl_item" => previous = record_impl(child, code, scope, item_test, result),
            "mod_item" => {
                record_module(child, code, scope, test, &attrs, &previous, result);
                previous.clear();
            }
            "use_declaration" | "struct_item" | "enum_item" | "trait_item" | "const_item"
            | "static_item" | "macro_invocation" => {
                record_shared(child, code, scope, item_test, result);
                previous.clear();
            }
            _ => {
                walk(child, code, scope, test, result);
                previous.clear();
            }
        }
        attrs.clear();
    }
}

pub fn parse(path: &Path, source: Vec<u8>) -> Source {
    let parser = RustParser::new(source, path, None);
    let root = parser.get_root();
    let mut result = Source::default();
    if root.has_error() {
        diagnostics(root, &mut result.diagnostics);
        if result.diagnostics.is_empty() {
            result
                .diagnostics
                .push("Rust parser reported invalid syntax".into());
        }
        return result;
    }
    walk(root, parser.get_code(), &[], false, &mut result);
    conditions(root, parser.get_code(), &mut result.conditions);
    result
}

#[cfg(test)]
mod test_parse {
    use crate::syntax::parse;
    use std::path::Path;

    #[test]
    fn associates_trait_methods_with_the_following_test_module() {
        let source = br#"
            impl SomeTrait for Thing {
                fn first(&self) {}
                fn second(&self) {}
            }
            #[cfg(test)]
            mod test_thing {
                #[test]
                fn checks_both() {}
            }
            fn unrelated() {}
        "#;
        let result = parse(Path::new("src/lib.rs"), source.to_vec());
        assert!(result.diagnostics().is_empty());
        let mut methods = 0;
        for unit in result.changed_units(&[(1, usize::MAX)]) {
            if unit.kind() == "trait_method" {
                methods += 1;
                let cases = result.candidates_for(unit);
                assert_eq!(cases.len(), 1);
                assert_eq!(cases[0].name(), "checks_both");
            }
            if unit.source_identity() == "unrelated" {
                assert!(result.candidates_for(unit).is_empty());
            }
        }
        assert_eq!(methods, 2);
    }

    #[test]
    fn preserves_named_parameter_case_ranges() {
        let source = b"#[rstest::rstest]\n#[case::first(1)]\n#[case::second(2)]\nfn example(#[case] value: u32) {}\n";
        let result = parse(Path::new("src/lib.rs"), source.to_vec());
        assert!(result.diagnostics().is_empty());
        let variants = result.changed_variants(&[(1, usize::MAX)]);
        assert_eq!(variants.len(), 2);
        assert_eq!((variants[0].1.name(), variants[0].1.start()), ("first", 2));
        assert_eq!((variants[1].1.name(), variants[1].1.start()), ("second", 3));
    }

    #[test]
    fn identifies_a_nested_function_with_its_enclosing_scope() {
        let source = b"fn outer() { if true { fn inner() {} inner(); } }";
        let result = parse(Path::new("src/lib.rs"), source.to_vec());
        let mut found = false;
        for unit in result.changed_units(&[(1, usize::MAX)]) {
            if unit.source_identity() == "outer::inner" {
                found = true;
            }
        }
        assert!(found);
    }

    #[test]
    fn reports_invalid_syntax() {
        let result = parse(Path::new("src/lib.rs"), b"fn incomplete(".to_vec());
        assert!(!result.diagnostics().is_empty());
    }

    #[test]
    fn recognizes_test_guarded_functions_and_methods() {
        let source =
            b"#[cfg(test)] fn helper() {}\nimpl Thing { #[cfg(test)] fn helper_method() {} }";
        let result = parse(Path::new("src/lib.rs"), source.to_vec());
        let mut count = 0;
        for unit in result.changed_units(&[(1, usize::MAX)]) {
            if unit.is_test() {
                count += 1;
            }
        }
        assert_eq!(count, 2);
    }
}

fn conditions(node: Node<'_>, code: &[u8], output: &mut Vec<String>) {
    if node.0.kind() == "attribute_item" {
        let attribute = contents(node, code);
        let compact: String = attribute.chars().filter(|c| !c.is_whitespace()).collect();
        if (compact.starts_with("#[cfg(") && compact != "#[cfg(test)]")
            || compact.starts_with("#[cfg_attr(")
        {
            output.push(format!("{}: {attribute}", bounds(node).0));
        }
    }
    for child in children(node) {
        conditions(child, code, output);
    }
}

fn diagnostics(node: Node<'_>, output: &mut Vec<String>) {
    if node.0.is_error() || node.0.is_missing() {
        let position = node.0.start_position();
        output.push(format!(
            "{}:{}: {}",
            position.row + 1,
            position.column + 1,
            if node.0.is_missing() {
                "missing syntax"
            } else {
                "unexpected syntax"
            }
        ));
        return;
    }
    if !node.has_error() {
        return;
    }
    for child in node.0.children(&mut node.0.walk()) {
        diagnostics(child.into(), output);
    }
}
