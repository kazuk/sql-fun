use crate::{
    SelectionResult,
    git::read_source,
    process::command,
    syntax::{Case, Source, parse as parse_syntax},
};
use ::serde_json::Value;
use std::{
    collections::{BTreeMap, BTreeSet},
    path::{Path, PathBuf},
};

pub(super) type TargetKey = (String, String, String);
pub(super) type ModuleMap = BTreeMap<String, Vec<ModuleContext>>;

pub(super) struct ModuleContext {
    prefix: Vec<String>,
    test_only: bool,
}

impl ModuleContext {
    pub(super) fn prefix(&self) -> &[String] {
        &self.prefix
    }
    pub(super) fn is_test_only(&self) -> bool {
        self.test_only
    }
}

pub(super) fn has_runnable_context(contexts: &[ModuleContext], test: bool) -> bool {
    test || contexts.iter().any(|context| !context.test_only)
}

pub(super) struct Targets(Vec<Target>);

impl Targets {
    pub(super) fn for_path(&self, path: &str) -> Vec<&Target> {
        let package = self
            .0
            .iter()
            .filter(|target| target.contains_path(path))
            .max_by_key(|target| target.package_depth())
            .map(|target| target.package());
        self.0
            .iter()
            .filter(|target| Some(target.package()) == package)
            .collect()
    }
}

#[derive(Clone)]
pub(super) struct Target {
    package: String,
    package_id: String,
    kind: String,
    name: String,
    root: String,
    package_dir: String,
}

impl Target {
    pub(super) fn package(&self) -> &str {
        &self.package
    }
    pub(super) fn package_id(&self) -> &str {
        &self.package_id
    }
    pub(super) fn kind(&self) -> &str {
        &self.kind
    }
    pub(super) fn name(&self) -> &str {
        &self.name
    }
    pub(super) fn root(&self) -> &str {
        &self.root
    }
    fn package_depth(&self) -> usize {
        self.package_dir.len()
    }
    fn contains_path(&self, path: &str) -> bool {
        self.package_dir.is_empty() || path.starts_with(&format!("{}/", self.package_dir))
    }
    pub(super) fn key(&self) -> TargetKey {
        (self.package.clone(), self.kind.clone(), self.name.clone())
    }
}

pub(super) fn targets(root: &Path) -> SelectionResult<Targets> {
    let data = command("cargo", ["metadata", "--format-version", "1", "--no-deps"])?;
    let metadata: Value = ::serde_json::from_slice(&data).map_err(|e| e.to_string())?;
    let mut targets = Vec::new();
    for package in metadata["packages"]
        .as_array()
        .ok_or("missing Cargo packages")?
    {
        let package_name = package["name"].as_str().ok_or("missing package name")?;
        let manifest = Path::new(
            package["manifest_path"]
                .as_str()
                .ok_or("missing manifest")?,
        );
        let package_dir = manifest
            .parent()
            .ok_or("invalid manifest")?
            .strip_prefix(root)
            .map_err(|e| e.to_string())?;
        for target in package["targets"]
            .as_array()
            .ok_or("missing Cargo targets")?
        {
            let kinds = target["kind"].as_array().ok_or("missing target kind")?;
            let kind = if kinds
                .iter()
                .any(|v| matches!(v.as_str(), Some("lib" | "proc-macro")))
            {
                "lib"
            } else if kinds.iter().any(|v| v.as_str() == Some("bin")) {
                "bin"
            } else {
                continue;
            };
            let source = Path::new(target["src_path"].as_str().ok_or("missing target source")?)
                .strip_prefix(root)
                .map_err(|e| e.to_string())?;
            targets.push(Target {
                package: package_name.into(),
                package_id: package["id"].as_str().ok_or("missing package ID")?.into(),
                kind: kind.into(),
                name: target["name"].as_str().ok_or("missing target name")?.into(),
                root: source.to_string_lossy().into_owned(),
                package_dir: package_dir.to_string_lossy().into_owned(),
            });
        }
    }
    Ok(Targets(targets))
}

pub(super) fn parse_cached(
    cache: &mut BTreeMap<String, Source>,
    head: &str,
    path: &str,
) -> SelectionResult<Source> {
    if let Some(value) = cache.get(path) {
        return Ok(value.clone());
    }
    let parsed = parse_syntax(Path::new(path), read_source(head, path)?);
    cache.insert(path.to_owned(), parsed.clone());
    Ok(parsed)
}

fn module_directory(path: &Path, is_root: bool) -> PathBuf {
    let parent = path.parent().unwrap_or_else(|| Path::new(""));
    if is_root || path.file_name().is_some_and(|name| name == "mod.rs") {
        return parent.to_path_buf();
    }
    parent.join(path.file_stem().unwrap_or_default())
}

struct ModuleVisitor<'a> {
    head: &'a str,
    cache: &'a mut BTreeMap<String, Source>,
    found: &'a mut ModuleMap,
    visited: BTreeSet<(String, Vec<String>, bool)>,
    unresolved: &'a mut Vec<Value>,
}

impl ModuleVisitor<'_> {
    fn visit(&mut self, path: &str, prefix: &[String], is_root: bool, test_only: bool) {
        if !self
            .visited
            .insert((path.to_owned(), prefix.to_vec(), test_only))
        {
            return;
        }
        self.found
            .entry(path.into())
            .or_default()
            .push(ModuleContext {
                prefix: prefix.to_vec(),
                test_only,
            });
        let parsed = match parse_cached(self.cache, self.head, path) {
            Ok(value) => value,
            Err(error) => {
                self.unresolved.push(
                    ::serde_json::json!({"kind":"module_read_failed", "path":path, "detail":error}),
                );
                return;
            }
        };
        if !parsed.diagnostics().is_empty() {
            self.unresolved
                .push(::serde_json::json!({"kind":"parse_error", "path":path, "detail":parsed.diagnostics()}));
            return;
        }
        for external in parsed.external_modules() {
            if external.has_custom_path() {
                self.unresolved.push(
                    ::serde_json::json!({"kind":"custom_module_path", "path":path, "module":external.name()}),
                );
                continue;
            }
            let dir = external.directory_under(module_directory(Path::new(path), is_root));
            let source = dir.join(format!("{}.rs", external.name()));
            let other = dir.join(external.name()).join("mod.rs");
            let candidates: Vec<String> = [source, other]
                .into_iter()
                .filter_map(|p| {
                    let value = p.to_string_lossy().into_owned();
                    if read_source(self.head, &value).is_ok() {
                        Some(value)
                    } else {
                        None
                    }
                })
                .collect();
            if candidates.len() != 1 {
                self.unresolved.push(::serde_json::json!({"kind":"unresolved_module", "path":path, "module":external.name(), "candidates":candidates}));
                continue;
            }
            let next = external.module_path(prefix);
            self.visit(
                &candidates[0],
                &next,
                false,
                test_only || external.is_test(),
            );
        }
    }
}

pub(super) fn discover_modules(
    head: &str,
    root: &str,
    cache: &mut BTreeMap<String, Source>,
    unresolved: &mut Vec<Value>,
) -> ModuleMap {
    let mut found = BTreeMap::new();
    ModuleVisitor {
        head,
        cache,
        found: &mut found,
        visited: BTreeSet::new(),
        unresolved,
    }
    .visit(root, &[], true, false);
    found
}

pub(super) fn inventory(target: &Target, features: &[String]) -> SelectionResult<Value> {
    let mut args = vec![
        "nextest".to_owned(),
        "list".into(),
        "--message-format".into(),
        "json".into(),
        "-p".into(),
        target.package.clone(),
    ];
    if target.kind == "lib" {
        args.push("--lib".into());
    } else {
        args.push("--bin".into());
        args.push(target.name.clone());
    }
    args.extend_from_slice(features);
    let bytes = command("cargo", &args)?;
    let list: Value = ::serde_json::from_slice(&bytes).map_err(|e| e.to_string())?;
    let suites = list["rust-suites"]
        .as_object()
        .ok_or("nextest inventory has no rust-suites map")?;
    for suite in suites.values() {
        if !suite["binary-id"].is_string() || !suite["testcases"].is_object() {
            return Err("nextest inventory has an unsupported suite format".into());
        }
    }
    Ok(list)
}

pub(super) struct InventoryMatches {
    cases: Vec<Value>,
    unrecognized: bool,
}

impl InventoryMatches {
    pub(super) fn is_empty(&self) -> bool {
        self.cases.is_empty()
    }
    pub(super) fn has_unrecognized_expansion(&self) -> bool {
        self.unrecognized
    }
    pub(super) fn into_cases(self) -> Vec<Value> {
        self.cases
    }
}

pub(super) fn matched_cases(
    list: &Value,
    case: &Case,
    prefix: &str,
    spans: &[(usize, usize)],
    attribute_only: bool,
) -> InventoryMatches {
    let parameterized = case.is_parameterized();
    let expected = case.expected_names(prefix, spans, attribute_only);
    let mut result = InventoryMatches {
        cases: Vec::new(),
        unrecognized: false,
    };
    if let Some(suites) = list["rust-suites"].as_object() {
        for suite in suites.values() {
            let Some(cases) = suite["testcases"].as_object() else {
                continue;
            };
            for (name, detail) in cases {
                if name != prefix && !(parameterized && name.starts_with(&format!("{prefix}::"))) {
                    continue;
                }
                if parameterized && name != prefix && !expected.contains(name) {
                    if !attribute_only {
                        result.unrecognized = true;
                    }
                    continue;
                }
                if attribute_only && name == prefix {
                    continue;
                }
                result.cases.push(::serde_json::json!({"binary_id":suite["binary-id"], "name":name, "ignored":detail["ignored"], "filter_match":detail["filter-match"]}));
            }
        }
    }
    result
}
