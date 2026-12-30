use crate::{
    SelectionResult,
    git::{Change, changes, git, ranges, read_source, revision},
    process::command,
    syntax::{Case, Source, Unit, parse as parse_syntax},
    targets::{
        ModuleMap, TargetKey, Targets, discover_modules, has_runnable_context, inventory,
        matched_cases, parse_cached, targets,
    },
};
use ::serde_json::Value;
use std::{
    collections::BTreeMap,
    env,
    path::{Path, PathBuf},
};

struct CaseResolver<'a> {
    head: &'a str,
    features: &'a [String],
    targets: &'a Targets,
    cache: &'a mut BTreeMap<String, Source>,
    modules: &'a mut BTreeMap<TargetKey, ModuleMap>,
    inventories: &'a mut BTreeMap<TargetKey, SelectionResult<Value>>,
    selections: &'a mut Vec<Value>,
    unresolved: &'a mut Vec<Value>,
}

struct CaseRequest<'a> {
    path: &'a str,
    identity: &'a str,
    candidates: &'a [Case],
    owners: &'a [&'a Unit],
    spans: &'a [(usize, usize)],
    test: bool,
    attribute_only: bool,
}

impl CaseResolver<'_> {
    fn resolve(&mut self, request: CaseRequest<'_>) {
        let CaseRequest {
            path,
            identity,
            candidates,
            owners,
            spans,
            test,
            attribute_only,
        } = request;
        let mut associated = false;
        for target in self.targets.for_path(path) {
            let key = target.key();
            if !self.modules.contains_key(&key) {
                let found = discover_modules(self.head, target.root(), self.cache, self.unresolved);
                self.modules.insert(key.clone(), found);
            }
            let Some(prefixes) = self.modules[&key].get(path) else {
                continue;
            };
            associated = true;
            if !has_runnable_context(prefixes, test) {
                self.unresolved.push(::serde_json::json!({"kind":"test_only_external_item", "path":path, "identity":identity}));
                continue;
            }
            if !self.inventories.contains_key(&key) {
                self.inventories
                    .insert(key.clone(), inventory(target, self.features));
            }
            let list = match &self.inventories[&key] {
                Ok(list) => list,
                Err(error) => {
                    self.unresolved.push(::serde_json::json!({"kind":"inventory_failed","package":target.package(),"target":target.name(),"detail":error}));
                    continue;
                }
            };
            for module in prefixes {
                if module.is_test_only() && !test {
                    self.unresolved.push(::serde_json::json!({"kind":"test_only_external_item", "path":path, "identity":identity}));
                    continue;
                }
                let module_owners = if module.is_test_only() {
                    self.unresolved.push(::serde_json::json!({"kind":"external_test_module_placement", "path":path, "identity":identity}));
                    self.unresolved.push(::serde_json::json!({"kind":"test_implementation_unknown", "path":path, "identity":identity}));
                    &[][..]
                } else {
                    owners
                };
                for case in candidates {
                    let case_name = case.full_name(module.prefix());
                    let cases = matched_cases(list, case, &case_name, spans, attribute_only);
                    if cases.has_unrecognized_expansion() {
                        self.unresolved.push(::serde_json::json!({"kind":"parameterized_expansion_unresolved","path":path,"case":case_name}));
                    }
                    if cases.is_empty() {
                        self.unresolved.push(::serde_json::json!({"kind":"case_not_in_inventory","path":path,"case":case_name,"target":target.name()}));
                    }
                    for found in cases.into_cases() {
                        if found["ignored"] != false || found["filter_match"]["status"] != "matches"
                        {
                            self.unresolved
                                .push(::serde_json::json!({"kind":"case_not_runnable","path":path,"case":found}));
                            continue;
                        }
                        if module_owners.is_empty() {
                            self.selections.push(::serde_json::json!({"unit":null,"package":target.package(),"package_id":target.package_id(),"target_kind":target.kind(),"target_name":target.name(),
                        "case":found,"test_source":{"path":path,"start":case.start(),"end":case.end()},"reason":"changed_test_ownership_unresolved"}));
                        }
                        for owner in module_owners {
                            let owner_name = owner.source_identity();
                            self.selections.push(::serde_json::json!({"unit":{"path":path,"identity":owner_name,"start":owner.start(),"end":owner.end()},
                        "package":target.package(),"package_id":target.package_id(),"target_kind":target.kind(),"target_name":target.name(),
                        "case":found,"test_source":{"path":path,"start":case.start(),"end":case.end()},
                        "reason":if test {"changed_test_structural_candidate"} else {"adjacent_test_module_candidate"}}));
                        }
                    }
                }
            }
        }
        if !associated {
            self.unresolved
                .push(::serde_json::json!({"kind":"no_unit_target_mapping","path":path,"identity":identity}));
        }
    }
}

fn resolve_boundaries(
    source: &Source,
    boundaries: &[usize],
    side: &str,
    path: &str,
    unresolved: &mut Vec<Value>,
) -> Vec<usize> {
    let mut anchors = Vec::new();
    for anchor in boundaries {
        if source.unique_function_at(*anchor) {
            anchors.push(*anchor);
        } else {
            unresolved.push(::serde_json::json!({"kind":"zero_length_boundary", "side":side, "path":path, "anchor":anchor}));
        }
    }
    anchors
}

struct SourceChange<'a> {
    side: &'a str,
    path: &'a str,
    source: &'a Source,
    spans: &'a [(usize, usize)],
    change: &'a Change,
    helper: bool,
}

struct Assessment<'a> {
    base: &'a str,
    head: &'a str,
    features: &'a [String],
    targets: &'a Targets,
    output: &'a mut Vec<Value>,
    changed_cases: &'a mut Vec<Value>,
    unresolved: &'a mut Vec<Value>,
    cache: &'a mut BTreeMap<String, Source>,
    target_modules: &'a mut BTreeMap<TargetKey, ModuleMap>,
    inventories: &'a mut BTreeMap<TargetKey, SelectionResult<Value>>,
    selections: &'a mut Vec<Value>,
}

impl Assessment<'_> {
    fn process_change(&mut self, change: Change) -> SelectionResult<()> {
        let base = self.base;
        let head = self.head;
        let unresolved = &mut *self.unresolved;
        let cache = &mut *self.cache;
        if !change.old_path().ends_with(".rs") && !change.new_path().ends_with(".rs") {
            unresolved.push(::serde_json::json!({"kind":"shared_input_change", "old_path":change.old_path(), "path":change.new_path(), "change":change.status()}));
            return Ok(());
        }
        let mut diff = ranges(base, head, &change)?;
        if diff.is_ambiguous() {
            unresolved.push(
                ::serde_json::json!({"kind":"ambiguous_file_diff", "old_path":change.old_path(), "path":change.new_path()}),
            );
            return Ok(());
        }
        let old = read_source(base, change.old_path())
            .ok()
            .map(|s| parse_syntax(Path::new(change.old_path()), s));
        let new = parse_cached(cache, head, change.new_path()).ok();
        if change.status().starts_with('R') {
            diff.mark_renamed();
        }
        if let Some(source) = &old {
            let anchors = resolve_boundaries(
                source,
                diff.old_boundaries(),
                "old",
                change.old_path(),
                unresolved,
            );
            diff.add_old_anchors(anchors);
        }
        if let Some(source) = &new {
            let anchors = resolve_boundaries(
                source,
                diff.head_boundaries(),
                "new",
                change.new_path(),
                unresolved,
            );
            diff.add_head_anchors(anchors);
        }
        if !change.status().starts_with('A') && old.is_none() {
            unresolved.push(
                ::serde_json::json!({"kind":"old_source_unavailable", "path":change.old_path()}),
            );
        }
        if !change.status().starts_with('D') && new.is_none() {
            unresolved.push(
                ::serde_json::json!({"kind":"head_source_unavailable", "path":change.new_path()}),
            );
        }
        for (side, path, source, spans) in [
            ("old", change.old_path(), old.as_ref(), diff.old()),
            ("new", change.new_path(), new.as_ref(), diff.head_lines()),
        ] {
            if let Some(source) = source {
                self.process_side(side, path, source, spans, &change);
            }
        }
        Ok(())
    }
    fn process_side(
        &mut self,
        side: &str,
        path: &str,
        source: &Source,
        spans: &[(usize, usize)],
        change: &Change,
    ) {
        let changed_cases = &mut *self.changed_cases;
        let unresolved = &mut *self.unresolved;
        if !source.diagnostics().is_empty() {
            unresolved.push(::serde_json::json!({"kind":"parse_error", "side":side, "path":path, "detail":source.diagnostics()}));
            return;
        }
        if side == "new" && !source.conditions().is_empty() {
            unresolved.push(::serde_json::json!({"kind":"conditional_compilation", "path":path,"conditions":source.conditions()}));
        }
        for (case, variant) in source.changed_variants(spans) {
            changed_cases.push(::serde_json::json!({"side":side,"path":path,"function":case.source_identity(),"variant":variant.name(),"start":variant.start(),"end":variant.end()}));
            if side == "old" {
                unresolved.push(::serde_json::json!({"kind":"old_parameter_case_inventory_unresolved","side":side,"path":path,"function":case.name(),"variant":variant.name()}));
            }
        }
        if side == "new" {
            for finding in source.placement() {
                let kind = if source.has_cfg_attr() {
                    "placement_review"
                } else {
                    "placement_violation"
                };
                unresolved.push(::serde_json::json!({"kind":kind, "path":path,"detail":finding}));
            }
        }
        let helper = Path::new(path)
            .components()
            .collect::<Vec<_>>()
            .windows(2)
            .any(|pair| {
                pair[0].as_os_str() == "src"
                    && (pair[1].as_os_str() == "test_helpers"
                        || pair[1].as_os_str() == "test_helpers.rs")
            });
        let context = SourceChange {
            side,
            path,
            source,
            spans,
            change,
            helper,
        };
        for unit in source.changed_units(spans) {
            self.process_unit(&context, unit);
        }
        for (start, end) in spans {
            if *end == usize::MAX {
                continue;
            }
            if !source.covers_span(*start, *end) {
                self.unresolved.push(::serde_json::json!({"kind":"unmapped_changed_lines","side":side,"path":path,"start":start,"end":end}));
            }
        }
    }
    fn process_unit(&mut self, context: &SourceChange<'_>, unit: &Unit) {
        let SourceChange {
            side,
            path,
            source,
            spans,
            change,
            helper,
        } = *context;
        let head = self.head;
        let features = self.features;
        let all_targets = self.targets;
        let output = &mut *self.output;
        let unresolved = &mut *self.unresolved;
        let cache = &mut *self.cache;
        let target_modules = &mut *self.target_modules;
        let inventories = &mut *self.inventories;
        let selections = &mut *self.selections;
        let identity = unit.source_identity();
        output.push(::serde_json::json!({"side":side,"path":path,"identity":identity,"kind":unit.kind(),"start":unit.start(),"end":unit.end(),"classification":if unit.is_test() || helper {"test"} else {"implementation_candidate"},"change":change.status()}));
        if side != "new" {
            return;
        }
        if unit.contains_macro() {
            unresolved.push(
                ::serde_json::json!({"kind":"macro_expansion_unresolved", "path":path,"identity":identity}),
            );
        }
        if helper {
            unresolved.push(
                ::serde_json::json!({"kind":"shared_test_helper_impact","path":path,"identity":identity}),
            );
            return;
        }
        if !unit.is_test() && unit.has_adjacent_test_module() && unit.has_ambiguous_association() {
            unresolved.push(::serde_json::json!({"kind":"ambiguous_inherent_impl_test_association","path":path,"identity":identity}));
            return;
        }
        let candidates = source.candidates_for(unit);
        let attribute_only = source.attribute_only_change(unit, spans);
        if attribute_only && !source.has_changed_variant(unit, spans) {
            unresolved.push(::serde_json::json!({"kind":"parameter_attribute_change", "path":path,"identity":identity,"detail":"case-to-inventory mapping is not established"}));
            return;
        }
        if candidates.is_empty() {
            let kind = unit.missing_case_reason();
            unresolved.push(::serde_json::json!({"kind":kind,"path":path,"identity":identity}));
            return;
        }
        let owners = source.owners_for(unit);
        if unit.is_test() && owners.is_empty() {
            unresolved.push(
                ::serde_json::json!({"kind":"test_implementation_unknown","path":path,"identity":identity}),
            );
        }
        CaseResolver {
            head,
            features,
            targets: all_targets,
            cache,
            modules: target_modules,
            inventories,
            selections,
            unresolved,
        }
        .resolve(CaseRequest {
            path,
            identity: &identity,
            candidates: &candidates,
            owners: &owners,
            spans,
            test: unit.is_test(),
            attribute_only,
        });
    }
}

#[derive(Default)]
struct UnitVersions<'a> {
    old: Vec<&'a Value>,
    new: Vec<&'a Value>,
}

fn relate_units(files: &[Change], units: &[Value], unresolved: &mut Vec<Value>) -> Vec<Value> {
    let mut relations = Vec::new();
    for file in files {
        let mut grouped: BTreeMap<(String, String), UnitVersions<'_>> = BTreeMap::new();
        for unit in units {
            let side = unit["side"].as_str().unwrap_or("");
            let path = unit["path"].as_str().unwrap_or("");
            if !((side == "old" && path == file.old_path())
                || (side == "new" && path == file.new_path()))
            {
                continue;
            }
            let key = (
                unit["identity"].as_str().unwrap_or("").to_owned(),
                unit["kind"].as_str().unwrap_or("").to_owned(),
            );
            let group = grouped.entry(key).or_default();
            if side == "old" {
                group.old.push(unit);
            } else {
                group.new.push(unit);
            }
        }
        for ((identity, kind), UnitVersions { old, new }) in grouped {
            if old.len() > 1 || new.len() > 1 {
                unresolved.push(
                    ::serde_json::json!({"kind":"ambiguous_unit_identity", "path":file.new_path(), "identity":identity}),
                );
                continue;
            }
            let relation = if old.is_empty() && file.status().starts_with('A') {
                "added"
            } else if new.is_empty() && file.status().starts_with('D') {
                "removed"
            } else if old.is_empty() {
                "added_or_unmatched"
            } else if new.is_empty() {
                "removed_or_unmatched"
            } else {
                "same_lexical_identity"
            };
            if relation.ends_with("unmatched") {
                unresolved.push(::serde_json::json!({"kind":"unit_identity_unmatched", "old_path":file.old_path(), "path":file.new_path(), "identity":identity}));
            }
            relations.push(::serde_json::json!({"identity":identity,"kind":kind,"relation":relation,"old":old.first(),"new":new.first()}));
        }
    }
    relations
}

pub(super) fn run() -> SelectionResult<Value> {
    let args: Vec<String> = env::args().skip(1).collect();
    if args.len() < 2 {
        return Err("usage: select-unit-tests BASE HEAD [--features FEATURES] [--all-features] [--no-default-features]".into());
    }
    let features = args[2..].to_vec();
    let mut index = 0;
    while index < features.len() {
        match features[index].as_str() {
            "--features" if index + 1 < features.len() => index += 2,
            "--all-features" | "--no-default-features" => index += 1,
            value => return Err(format!("unsupported feature option: {value}")),
        }
    }
    let base = revision(&args[0])?;
    let head = revision(&args[1])?;
    if revision("HEAD")? != head {
        return Err("checkout HEAD does not match requested head".into());
    }
    if !git(&["status", "--porcelain", "--untracked-files=normal"])?.is_empty() {
        return Err("checkout must be clean".into());
    }
    let root = PathBuf::from(git(&["rev-parse", "--show-toplevel"])?.trim());
    let changed = changes(&base, &head)?;
    let files: Vec<_> = changed
        .iter()
        .map(|file| ::serde_json::json!({"old_path":file.old_path(),"new_path":file.new_path(),"status":file.status()}))
        .collect();
    let all_targets = targets(&root)?;
    let mut output = Vec::new();
    let mut changed_cases = Vec::new();
    let mut unresolved = Vec::new();
    let mut cache = BTreeMap::new();
    let mut target_modules: BTreeMap<TargetKey, ModuleMap> = BTreeMap::new();
    let mut inventories = BTreeMap::new();
    let mut selections = Vec::new();
    {
        let mut assessment = Assessment {
            base: &base,
            head: &head,
            features: &features,
            targets: &all_targets,
            output: &mut output,
            changed_cases: &mut changed_cases,
            unresolved: &mut unresolved,
            cache: &mut cache,
            target_modules: &mut target_modules,
            inventories: &mut inventories,
            selections: &mut selections,
        };
        for change in &changed {
            assessment.process_change(change.clone())?;
        }
    }
    let mut unit_relations = relate_units(&changed, &output, &mut unresolved);
    for items in [
        &mut output,
        &mut unit_relations,
        &mut changed_cases,
        &mut selections,
        &mut unresolved,
    ] {
        items.sort_by_key(Value::to_string);
        items.dedup();
    }
    let rustc = String::from_utf8(command("rustc", ["--version", "--verbose"])?)
        .map_err(|error| error.to_string())?;
    let nextest = String::from_utf8(command("cargo", ["nextest", "--version"])?)
        .map_err(|error| error.to_string())?;
    Ok(
        ::serde_json::json!({"version":1,"base":base,"head":head,"features":features,"rustc":rustc.trim(),"nextest":nextest.trim(),"build_target":env::var("CARGO_BUILD_TARGET").ok(),"analyzer_commit":env::var("SQL_FUN_SELECTOR_ANALYZER_COMMIT").unwrap_or_default(),"limitations":["syntax does not establish behavioral ownership or resolve macro expansion, cfg combinations, and cross-crate dependencies", "Cargo configuration and environment can affect the inventory"],"files":files,"changed_units":output,"unit_relations":unit_relations,"changed_cases":changed_cases,"selections":selections,"unresolved":unresolved}),
    )
}
