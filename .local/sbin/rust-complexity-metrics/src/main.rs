use std::io::{self, Write as _};
use std::path::Path;
use std::{env, fs};

use ::rust_code_analysis::{FuncSpace, Node, ParserTrait as _, RustParser, SpaceKind, metrics};
use ::serde_json::json;

fn field<'a>(node: Node<'a>, field: &str, code: &'a [u8]) -> Option<&'a str> {
    node.0.child_by_field_name(field)?.utf8_text(code).ok()
}

fn scope(node: Node<'_>, code: &[u8]) -> Option<String> {
    let name = field(node, "name", code);
    let label = match node.0.kind() {
        "mod_item" => format!("mod {}", name?),
        "const_item" => format!("const {}", name?),
        "static_item" => format!("static {}", name?),
        "trait_item" => format!("trait {}", name?),
        "function_item" => format!("fn {}", name?),
        "impl_item" => {
            let ty = field(node, "type", code)?;
            match field(node, "trait", code) {
                Some(trait_name) => format!("<{ty} as {trait_name}>"),
                None => format!("<{ty}>"),
            }
        }
        _ => return None,
    };
    let mut conditions = Vec::new();
    let mut sibling = node.0.prev_named_sibling();

    while let Some(previous) = sibling {
        match previous.kind() {
            "attribute_item" => {
                let text = previous.utf8_text(code).ok()?;
                if matches!(
                    text.trim_start_matches("#[")
                        .trim_start()
                        .split(['(', ' '])
                        .next(),
                    Some("cfg" | "cfg_attr")
                ) {
                    conditions.push(text);
                }
            }
            "line_comment" | "block_comment" => {}
            _ => break,
        }
        sibling = previous.prev_named_sibling();
    }

    let mut label = label.split_whitespace().collect::<Vec<_>>().join(" ");
    for condition in conditions.into_iter().rev() {
        label.push(' ');
        label.push_str(&condition.replace('\n', " "));
    }
    Some(label)
}

struct Function<'a> {
    name: &'a str,
    identity: String,
    start: usize,
    end: usize,
}

fn collect_functions<'a>(
    node: Node<'a>,
    code: &'a [u8],
    scopes: &mut Vec<String>,
    functions: &mut Vec<Function<'a>>,
) {
    let scope = scope(node, code);
    if let Some(label) = &scope {
        scopes.push(label.clone());
    }
    if node.0.kind() == "function_item"
        && let Some(name) = field(node, "name", code)
    {
        functions.push(Function {
            name,
            identity: scopes.join("::"),
            start: node.0.start_position().row + 1,
            end: node.0.end_position().row + 1,
        });
    }
    for child in node.0.named_children(&mut node.0.walk()) {
        collect_functions(child.into(), code, scopes, functions);
    }
    if scope.is_some() {
        scopes.pop();
    }
}

fn named_spaces(space: &FuncSpace) -> impl Iterator<Item = &FuncSpace> {
    let mut pending = vec![space];
    std::iter::from_fn(move || {
        while let Some(space) = pending.pop() {
            pending.extend(space.spaces.iter().rev());
            if space.kind == SpaceKind::Function && space.name.as_deref() != Some("<anonymous>") {
                return Some(space);
            }
        }
        None
    })
}

fn collect_parse_diagnostics(node: Node<'_>, diagnostics: &mut Vec<String>) {
    if !node.has_error() {
        return;
    }
    let syntax = node.0;
    if syntax.is_error() || syntax.is_missing() {
        let start = syntax.start_position();
        let detail = if syntax.is_missing() {
            format!("missing {}", syntax.kind())
        } else {
            "unexpected Rust syntax".to_owned()
        };
        diagnostics.push(format!("{}:{}: {detail}", start.row + 1, start.column + 1));
        return;
    }
    for child in syntax.children(&mut syntax.walk()) {
        collect_parse_diagnostics(child.into(), diagnostics);
    }
}

fn analyze(path: &Path, output: &mut impl io::Write) -> Result<(), Box<dyn std::error::Error>> {
    let parser = RustParser::new(fs::read(path)?, path, None);
    let root = parser.get_root();
    if root.has_error() {
        let mut diagnostics = Vec::new();
        collect_parse_diagnostics(root, &mut diagnostics);
        let excluded = json!({ "path": path, "parse_diagnostics": diagnostics });
        writeln!(output, "{excluded}")?;
        return Ok(());
    }
    let measures = metrics(&parser, path).ok_or("analyzer returned no metrics")?;
    let mut functions = Vec::new();
    collect_functions(root, parser.get_code(), &mut Vec::new(), &mut functions);
    let spaces: Vec<_> = named_spaces(&measures).collect();

    if functions.len() != spaces.len() {
        return Err("syntax and metrics disagree on the number of named functions".into());
    }
    // Both walks are in source order. Checking names and line ranges also
    // catches a change in the upstream metrics tree's traversal contract.
    for (function, space) in functions.into_iter().zip(spaces) {
        if space.name.as_deref() != Some(function.name)
            || (space.start_line, space.end_line) != (function.start, function.end)
        {
            return Err(format!("syntax and metrics disagree at line {}", function.start).into());
        }
        let row = json!({
            "path": path,
            "scope": function.identity,
            "start": function.start,
            "end": function.end,
            "cognitive": space.metrics.cognitive.cognitive_sum(),
            "cyclomatic": space.metrics.cyclomatic.cyclomatic_sum(),
            "lloc": space.metrics.loc.lloc(),
        });
        writeln!(output, "{row}")?;
    }
    Ok(())
}

fn main() -> std::process::ExitCode {
    let mut failed = false;
    let mut output = io::BufWriter::new(io::stdout().lock());
    for path in env::args_os().skip(1) {
        let path = Path::new(&path);
        if let Err(error) = analyze(path, &mut output) {
            eprintln!("{}: {error}", path.display());
            failed = true;
        }
    }
    if let Err(error) = output.flush() {
        eprintln!("Could not write metrics: {error}");
        failed = true;
    }
    if failed {
        std::process::ExitCode::FAILURE
    } else {
        std::process::ExitCode::SUCCESS
    }
}
