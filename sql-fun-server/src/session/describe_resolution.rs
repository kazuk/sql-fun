//! Resolve each resource key against the effective catalog.

use crate::{
    json_rpc::JsonRpcError,
    session::resource_id::{ResourceKey, RoutineKind, RoutineSignature, TypeIdentity},
};
use ::sql_fun_server_api::payloads::ListObjectKind as Kind;
use ::sql_fun_sqlast::{
    ast::Dialect,
    catalog_objects::{
        AccessMethod, Cast, Collation, Conversion, ForeignDataWrapper, ForeignTable, Function,
        Index, Language, OperatorClass, OperatorFamily, Rule, Schema, Sequence, Table, Tablespace,
        TextSearchConfiguration, TextSearchDictionary, TextSearchParser, TextSearchTemplate,
        Trigger, Type, View,
    },
    context::{
        BaseParseContext, CastCatalogLayer, ExtensionDefinition, ForeignDataWrapperId,
        ForeignServerBinding,
    },
    names::{FullName, OperatorName},
    sem::{
        BinaryOperatorDefinition, Kind as RelationKind, OperatorFamilyKey, OperatorKind,
        OverloadVariant, RuleIdentity, TriggerIdentity, TypeReference, UnaryOperatorDefinition,
    },
};

#[expect(
    dead_code,
    reason = "concrete description adapters land in follow-up issues"
)]
pub(super) enum ResolvedTarget<'a> {
    Schema(&'a Schema),
    Language(&'a Language),
    Table(&'a Table),
    ForeignTable(&'a ForeignTable),
    View(&'a View),
    MaterializedView(&'a View),
    Sequence(&'a Sequence),
    Type(&'a Type),
    Index(&'a Index),
    Extension(ExtensionDefinition<'a>),
    ForeignDataWrapper(ForeignDataWrapperId, &'a ForeignDataWrapper),
    ForeignServer(&'a ForeignServerBinding),
    AccessMethod(&'a AccessMethod),
    Tablespace(&'a Tablespace),
    Collation(&'a Collation),
    Conversion(&'a Conversion),
    TextSearchParser(&'a TextSearchParser),
    TextSearchConfiguration(&'a TextSearchConfiguration),
    TextSearchTemplate(&'a TextSearchTemplate),
    TextSearchDictionary(&'a TextSearchDictionary),
    Routine(RoutineKind, &'a FullName, ResolvedRoutine),
    BinaryOperator(&'a FullName, &'a BinaryOperatorDefinition),
    LeftUnaryOperator(&'a FullName, &'a UnaryOperatorDefinition),
    RightUnaryOperator(&'a FullName, &'a UnaryOperatorDefinition),
    Cast(TypeReference, TypeReference, &'a Cast),
    Rule(&'a Rule),
    Trigger(&'a Trigger),
    OperatorClass(&'a OperatorClass),
    OperatorFamily(&'a OperatorFamily),
}

pub(super) struct ResolvedRoutine {
    definition: Box<Function>,
    overload_index: usize,
}

impl ResolvedRoutine {
    pub(super) const fn definition(&self) -> &Function {
        &self.definition
    }

    pub(super) fn overload(&self) -> &OverloadVariant {
        self.definition()
            .overloads()
            .get_at(self.overload_index)
            .expect("resolved overload belongs to its retained definition")
    }
}

impl ResolvedTarget<'_> {
    pub(super) const fn kind(&self) -> Kind {
        match self {
            Self::Schema(_) => Kind::Schema,
            Self::Language(_) => Kind::Language,
            Self::Table(_) | Self::ForeignTable(_) => Kind::Table,
            Self::View(_) => Kind::View,
            Self::MaterializedView(_) => Kind::MaterializedView,
            Self::Sequence(_) => Kind::Sequence,
            Self::Type(_) => Kind::Type,
            Self::Index(_) => Kind::Index,
            Self::Extension(..) => Kind::Extension,
            Self::ForeignDataWrapper(..) => Kind::ForeignDataWrapper,
            Self::ForeignServer(_) => Kind::ForeignServer,
            Self::AccessMethod(_) => Kind::AccessMethod,
            Self::Tablespace(_) => Kind::Tablespace,
            Self::Collation(_) => Kind::Collation,
            Self::Conversion(_) => Kind::Conversion,
            Self::TextSearchParser(_) => Kind::TextSearchParser,
            Self::TextSearchConfiguration(_) => Kind::TextSearchConfiguration,
            Self::TextSearchTemplate(_) => Kind::TextSearchTemplate,
            Self::TextSearchDictionary(_) => Kind::TextSearchDictionary,
            Self::Routine(RoutineKind::Function, ..) => Kind::Function,
            Self::Routine(RoutineKind::Procedure, ..) => Kind::Procedure,
            Self::Routine(RoutineKind::Aggregate, ..) => Kind::Aggregate,
            Self::BinaryOperator(..)
            | Self::LeftUnaryOperator(..)
            | Self::RightUnaryOperator(..) => Kind::Operator,
            Self::Cast(..) => Kind::Cast,
            Self::Rule(_) => Kind::Rule,
            Self::Trigger(_) => Kind::Trigger,
            Self::OperatorClass(_) => Kind::OperatorClass,
            Self::OperatorFamily(_) => Kind::OperatorFamily,
        }
    }
}

pub(super) fn resolve<'a>(
    catalog: &'a dyn BaseParseContext,
    key: &'a ResourceKey,
) -> Result<ResolvedTarget<'a>, JsonRpcError> {
    lookup(catalog, key)?.ok_or_else(|| JsonRpcError::describe_error(-32054, "resource not found"))
}

fn lookup_collation<'a>(
    catalog: &'a dyn BaseParseContext,
    name: &FullName,
) -> Option<ResolvedTarget<'a>> {
    catalog
        .collation_definition(name)
        .map(ResolvedTarget::Collation)
}
fn lookup_conversion<'a>(
    catalog: &'a dyn BaseParseContext,
    name: &FullName,
) -> Option<ResolvedTarget<'a>> {
    catalog.conversion(name).map(ResolvedTarget::Conversion)
}
fn lookup_parser<'a>(
    catalog: &'a dyn BaseParseContext,
    name: &FullName,
) -> Option<ResolvedTarget<'a>> {
    catalog
        .text_search_parser(name)
        .map(ResolvedTarget::TextSearchParser)
}
fn lookup_configuration<'a>(
    catalog: &'a dyn BaseParseContext,
    name: &FullName,
) -> Option<ResolvedTarget<'a>> {
    catalog
        .text_search_configuration(name)
        .map(ResolvedTarget::TextSearchConfiguration)
}

fn lookup<'a>(
    catalog: &'a dyn BaseParseContext,
    key: &'a ResourceKey,
) -> Result<Option<ResolvedTarget<'a>>, JsonRpcError> {
    use self::{ResolvedTarget as Target, ResourceKey as Key};
    let target = match key {
        Key::Language(name) => catalog.language_definition(name).map(Target::Language),
        Key::Schema(name) => {
            global_entry(name, |name| catalog.schema_definition(name)).map(Target::Schema)
        }
        Key::Extension(name) => global_entry(name, |name| {
            catalog.extension_definition(name).map(Target::Extension)
        }),
        Key::ForeignDataWrapper(name) => wrapper(catalog, name),
        Key::ForeignServer(name) => {
            global_entry(name, |name| catalog.foreign_server(name)).map(Target::ForeignServer)
        }
        Key::Tablespace(name) => {
            global_entry(name, |name| catalog.tablespace(name)).map(Target::Tablespace)
        }
        Key::AccessMethod(name) => {
            global_entry(name, |name| catalog.access_method(name)).map(Target::AccessMethod)
        }
        Key::Collation(name) => lookup_collation(catalog, name),
        Key::Conversion(name) => lookup_conversion(catalog, name),
        Key::TextSearchParser(name) => lookup_parser(catalog, name),
        Key::TextSearchConfiguration(name) => lookup_configuration(catalog, name),
        Key::TextSearchTemplate(name) => catalog
            .text_search_template(name)
            .map(Target::TextSearchTemplate),
        Key::TextSearchDictionary(name) => catalog
            .text_search_dictionary(name)
            .map(Target::TextSearchDictionary),
        Key::Type(name) => catalog.get_type_impl(name).map(Target::Type),
        Key::Table(name) if visible_relation(catalog, name, RelationKind::ForeignTable) => {
            catalog.foreign_table(name).map(Target::ForeignTable)
        }
        Key::Table(name) if visible_relation(catalog, name, RelationKind::Table) => {
            catalog.get_table_impl(name).map(Target::Table)
        }
        Key::View(name) if visible_relation(catalog, name, RelationKind::View) => {
            catalog.get_view_impl(name).map(Target::View)
        }
        Key::MaterializedView(name)
            if visible_relation(catalog, name, RelationKind::MaterializedView) =>
        {
            catalog.get_view_impl(name).map(Target::MaterializedView)
        }
        Key::Sequence(name) if visible_relation(catalog, name, RelationKind::Sequence) => {
            catalog.get_sequence_impl(name).map(Target::Sequence)
        }
        Key::Index(name) if visible_relation(catalog, name, RelationKind::Index) => catalog
            .get_index_impl(name)
            .filter(|index| index.sql_name().is_some())
            .map(Target::Index),
        Key::Table(_)
        | Key::View(_)
        | Key::MaterializedView(_)
        | Key::Sequence(_)
        | Key::Index(_) => None,
        Key::Routine(kind, name, signature) => return routine(catalog, *kind, name, signature),
        Key::Operator(name, left, right) => {
            return operator(catalog, name, left, right);
        }
        Key::Cast(source, target) => {
            return cast(catalog, source, target);
        }
        Key::Rule(parent, name) => catalog
            .rule(&RuleIdentity::new(parent, name))
            .map(Target::Rule),
        Key::Trigger(parent, name) => {
            let identity = match parent {
                Some(parent) => TriggerIdentity::postgres(parent, name),
                None => TriggerIdentity::sqlite(name),
            };
            if identity.name() != name {
                return Ok(None);
            }
            catalog
                .trigger(&identity)
                .filter(|trigger| trigger.identity().name() == name)
                .map(Target::Trigger)
        }
        Key::OperatorClass(name, method) => catalog
            .operator_class_definition(name, method)
            .filter(|class| class.qualified_name() == *name)
            .map(Target::OperatorClass),
        Key::OperatorFamily(name, method) => catalog
            .operator_family(&OperatorFamilyKey::new(name.clone(), method))
            .map(Target::OperatorFamily),
    };
    Ok(target)
}

fn wrapper<'a>(catalog: &'a dyn BaseParseContext, name: &FullName) -> Option<ResolvedTarget<'a>> {
    let id = global_entry(name, |name| catalog.foreign_data_wrapper_id(name))?;
    let definition = catalog.foreign_data_wrapper_by_id(id)?;
    Some(ResolvedTarget::ForeignDataWrapper(id, definition))
}

fn global_entry<'a, T>(name: &'a FullName, lookup: impl FnOnce(&'a str) -> Option<T>) -> Option<T> {
    if name.schema().is_some() {
        None
    } else {
        lookup(name.name().as_str())
    }
}

fn visible_relation(catalog: &dyn BaseParseContext, name: &FullName, kind: RelationKind) -> bool {
    let canonical =
        Dialect::from(catalog.metadata()) != Dialect::sqlite() || name.sqlite_identity() == *name;
    canonical && catalog.object_kind(name) == Some(kind)
}

fn unique<T>(mut candidates: impl Iterator<Item = T>) -> Result<Option<T>, JsonRpcError> {
    let resolved = candidates.next();
    if candidates.next().is_some() {
        Err(JsonRpcError::describe_error(
            -32011,
            "ambiguous resource identity",
        ))
    } else {
        Ok(resolved)
    }
}

fn routine<'a>(
    catalog: &dyn BaseParseContext,
    kind: RoutineKind,
    name: &'a FullName,
    signature: &RoutineSignature,
) -> Result<Option<ResolvedTarget<'a>>, JsonRpcError> {
    let mut definitions = catalog.routine_definitions(name);
    let candidate = unique(
        definitions
            .iter()
            .enumerate()
            .filter(|(_, definition)| RoutineKind::of(definition) == kind)
            .flat_map(|(definition_index, definition)| {
                definition
                    .overloads()
                    .iter()
                    .enumerate()
                    .filter(|(_, overload)| signature.matches(overload, catalog))
                    .map(move |(overload_index, _)| (definition_index, overload_index))
            }),
    )?;
    Ok(candidate.map(|(definition_index, overload_index)| {
        ResolvedTarget::Routine(
            kind,
            name,
            ResolvedRoutine {
                definition: Box::new(definitions.swap_remove(definition_index)),
                overload_index,
            },
        )
    }))
}

fn operator<'a>(
    catalog: &'a dyn BaseParseContext,
    name: &'a FullName,
    left: &TypeIdentity,
    right: &TypeIdentity,
) -> Result<Option<ResolvedTarget<'a>>, JsonRpcError> {
    if name.catalog().is_some() {
        return Ok(None);
    }
    let operator = OperatorName::from_full_name(name);
    let Some(kind) = OperatorKind::from_operands(!left.is_absent(), !right.is_absent()) else {
        return Ok(None);
    };
    let Some(group) = catalog.get_operator_op(&operator, kind) else {
        return Ok(None);
    };
    let selected = group
        .select_unique(left.operator_operand(), right.operator_operand(), catalog)
        .map_err(|_| JsonRpcError::describe_error(-32011, "ambiguous resource identity"))?;
    Ok(selected.map(|entry| {
        if let Some(binary) = entry.binary() {
            ResolvedTarget::BinaryOperator(name, binary)
        } else if let Some(left) = entry.left_unary() {
            ResolvedTarget::LeftUnaryOperator(name, left)
        } else {
            ResolvedTarget::RightUnaryOperator(
                name,
                entry.right_unary().expect("selected operator has a kind"),
            )
        }
    }))
}

fn cast<'a>(
    mut layer: &'a dyn BaseParseContext,
    source: &TypeIdentity,
    target: &TypeIdentity,
) -> Result<Option<ResolvedTarget<'a>>, JsonRpcError> {
    let catalog = layer;
    loop {
        let matches = layer
            .local_cast_sources()
            .into_iter()
            .filter(|key| source.matches(key, catalog))
            .flat_map(|source| {
                layer
                    .local_cast_targets(&source)
                    .into_iter()
                    .filter(|key| target.matches(key, catalog))
                    .filter_map(move |target| {
                        if !catalog.has_declared_cast(&source, &target) {
                            return None;
                        }
                        layer
                            .local_declared_cast(&source, &target)
                            .map(|entry| ResolvedTarget::Cast(source.clone(), target, entry))
                    })
            });
        if let Some(definition) = unique(matches)? {
            return Ok(Some(definition));
        }
        match layer.cast_catalog_layer() {
            CastCatalogLayer::Builtin => return Ok(None),
            CastCatalogLayer::Schema(parent) => layer = parent,
        }
    }
}

#[cfg(test)]
mod exact_resolution_tests {
    use crate::{
        schema_cache::SchemaProject,
        session::{
            describe_resolution::{ResolvedTarget, resolve},
            resource_id::ResourceKey,
        },
    };

    #[tokio::test]
    async fn resolves_the_retained_inherited_overload_and_operator_signature() {
        let project = SchemaProject::new();
        std::fs::write(
            project.builtin_sql(),
            r"
            CREATE FUNCTION public.overloaded(int4) RETURNS int4 LANGUAGE SQL AS 'SELECT $1';
            CREATE FUNCTION public.overloaded(int4[]) RETURNS int4[] LANGUAGE SQL AS 'SELECT $1';
            CREATE OPERATOR public.## (RIGHTARG = int4, FUNCTION = public.overloaded);
            ",
        )
        .unwrap();
        let schema = project.initialized_schema(&project.service()).await;
        let catalog = schema.base_context();
        let key =
            ResourceKey::parse("func:public.overloaded:1:I!pg_catalog.int4[]:pg_catalog.int4[]")
                .unwrap();
        let Ok(ResolvedTarget::Routine(_, _, routine)) = resolve(catalog, &key) else {
            panic!("expected the inherited array overload");
        };
        let overload = routine.overload();
        assert_eq!(overload.ret_type().as_ref().unwrap().is_array(), Some(true));
        assert!(
            routine
                .definition()
                .overloads()
                .iter()
                .any(|retained| std::ptr::eq(retained, overload))
        );

        let key = ResourceKey::parse("operator:public.%23%23:!:pg_catalog.int4").unwrap();
        assert!(matches!(
            resolve(catalog, &key),
            Ok(ResolvedTarget::RightUnaryOperator(..))
        ));

        for wire in [
            "func:public.overloaded:1:I!pg_catalog.int4[]:pg_catalog.int4",
            "func:public.overloaded:1:ID+!pg_catalog.int4[]:pg_catalog.int4[]",
            "operator:public.%23%23:!:pg_catalog.int4[]",
        ] {
            let key = ResourceKey::parse(wire).unwrap();
            assert!(resolve(catalog, &key).is_err(), "{wire}");
        }
    }
}
