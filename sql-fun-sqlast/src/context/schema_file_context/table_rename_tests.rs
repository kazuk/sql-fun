//! Enduring SQL-to-catalog rename contracts with explicit metadata.

#[cfg(feature = "sqlite")]
use crate::names::FullName as NamesFullName;
use crate::{
    context::{
        GetSourcePathWithSpan, ObjectInfoRead, ParseContext, SearchPathWrite, TableInfoRead,
        TypeInfoRead, dependency::DependencyInfoRead,
    },
    names::SchemaName,
    sem::{ColumnConstraint, QueryMetadata, SemAst, TypeReference},
    test_helpers,
    test_helpers::apply_ownership_sql,
};

#[rstest::rstest]
#[case::scalar("public.before_name", false)]
#[case::array("public.before_name[]", true)]
fn renamed_table_updates_retained_base_type_element(
    #[case] element: &str,
    #[case] array: bool,
) -> testresult::TestResult {
    let context = test_helpers::table_layer(true)?;
    let context = apply_ownership_sql(context, "CREATE TYPE public.custom")?.into_context();
    let create = format!(
        "CREATE TYPE public.custom (INPUT = custom_in, OUTPUT = custom_out, SUBSCRIPT = pg_catalog.jsonb_subscript_handler, ELEMENT = {element})"
    );
    let context = apply_ownership_sql(context, &create)?.into_context();
    let custom = test_helpers::table_rename_name("custom");
    let definition = context.get_type_impl(&custom).unwrap();
    let original_identity = definition.type_reference().cloned();
    let old_element = TypeReference::bind_catalog_name(
        &context,
        &test_helpers::table_rename_name("before_name"),
        array,
    )
    .unwrap();
    assert_eq!(
        definition.base_type_options().unwrap().element(),
        Some(Some(&old_element))
    );

    let context = apply_ownership_sql(
        context,
        "ALTER TABLE public.before_name RENAME TO after_name",
    )?
    .into_context();
    let definition = context.get_type_impl(&custom).unwrap();
    let new_element = TypeReference::bind_catalog_name(
        &context,
        &test_helpers::table_rename_name("after_name"),
        array,
    )
    .unwrap();
    assert_eq!(definition.type_reference(), original_identity.as_ref());
    assert_eq!(
        definition.base_type_options().unwrap().element(),
        Some(Some(&new_element))
    );
    Ok(())
}

#[rstest::rstest]
#[case::unqualified("ALTER TABLE before_name RENAME TO after_name")]
#[case::qualified("ALTER TABLE public.before_name RENAME TO after_name")]
fn renamed_table_replaces_the_catalog_identity(
    #[case] sql: &str,
    #[values(false, true)] inherited: bool,
) -> testresult::TestResult {
    let context = test_helpers::table_layer(inherited)?;
    let old = test_helpers::table_rename_name("before_name");
    let new = test_helpers::table_rename_name("after_name");
    let original_source = context
        .get_table_impl(&old)
        .unwrap()
        .get_source_path_with_span()
        .clone();
    let result = apply_ownership_sql(context, sql)?;
    let statement = result
        .ast()
        .alter_table_statement()
        .expect("analyzed rename");
    assert!(statement.validate_analysis().is_ok());
    assert_eq!(
        statement
            .resolved_target(result.context())
            .unwrap()
            .full_name(),
        &new
    );
    assert_eq!(statement.rename_destination().unwrap().full_name(), &new);
    let context = result.into_context();
    assert!(context.get_table_impl(&old).is_none());
    assert!(context.object_kind(&old).is_none());
    assert!(context.get_type_impl(&old).is_none());
    assert_eq!(
        context.get_table_impl(&new).unwrap().name().full_name(),
        &new
    );
    assert_eq!(
        context
            .get_table_impl(&new)
            .unwrap()
            .get_source_path_with_span()
            .span(),
        original_source.span()
    );
    assert_eq!(
        context
            .get_table_impl(&new)
            .unwrap()
            .get_source_path_with_span()
            .source_path(),
        original_source.source_path()
    );
    assert!(context.get_type_impl(&new).is_some());
    let history = context.get_table_impl(&new).unwrap().alter_statements();
    assert_eq!(history.len(), 1);
    assert_eq!(
        history[0].resolved_target(&context).unwrap().full_name(),
        &new
    );
    test_helpers::assert_select(context, "SELECT id FROM after_name")?;
    Ok(())
}

#[rstest::rstest]
#[case::missing("ALTER TABLE missing RENAME TO after_name", "missing", 1)]
#[case::if_exists("ALTER TABLE IF EXISTS missing RENAME TO after_name", "missing", 0)]
#[case::same_name("ALTER TABLE before_name RENAME TO before_name", "before_name", 1)]
#[case::occupied_table("ALTER TABLE before_name RENAME TO occupied", "before_name", 1)]
#[case::occupied_type("ALTER TABLE before_name RENAME TO type_only", "before_name", 1)]
fn rejected_or_skipped_rename_preserves_the_catalog(
    #[case] sql: &str,
    #[case] requested: &str,
    #[case] problem_count: usize,
) -> testresult::TestResult {
    let context = test_helpers::conflicting_layer()?;
    let result = apply_ownership_sql(context, sql)?;
    let statement = result
        .ast()
        .alter_table_statement()
        .expect("analyzed rename");
    assert_eq!(statement.is_no_op(), problem_count == 0);
    assert_eq!(statement.validate_analysis().is_err(), problem_count != 0);
    assert_eq!(statement.table().full_name().name().as_str(), requested);
    assert_eq!(result.context().problems().len(), problem_count);
    assert!(
        result
            .context()
            .get_table_impl(&test_helpers::table_rename_name("before_name"))
            .is_some()
    );
    assert!(
        result
            .context()
            .get_table_impl(&test_helpers::table_rename_name("after_name"))
            .is_none()
    );
    test_helpers::assert_select(result.into_context(), "SELECT id FROM before_name")?;
    Ok(())
}

#[test]
fn freeze_repeated_renames_and_old_name_reuse_preserve_parent() -> testresult::TestResult {
    let context = test_helpers::table_layer(false)?;
    let parent = context.freeze();
    let original_name = test_helpers::table_rename_name("before_name");
    let original = parent.get_table_impl(&original_name).unwrap().id();
    let row_type = parent.get_type_impl(&original_name).unwrap();
    let context = test_helpers::table_rename_child(&parent);
    let context = apply_ownership_sql(context, "ALTER TABLE before_name RENAME TO middle_name")?
        .into_context();
    let context =
        apply_ownership_sql(context, "CREATE TABLE before_name(other integer)")?.into_context();
    let frozen = context.freeze();
    let context = test_helpers::table_rename_child(&frozen);
    let context = apply_ownership_sql(context, "ALTER TABLE middle_name RENAME TO after_name")?
        .into_context();
    assert!(
        parent
            .get_table_impl(&test_helpers::table_rename_name("before_name"))
            .is_some()
    );
    assert!(
        parent
            .get_table_impl(&test_helpers::table_rename_name("after_name"))
            .is_none()
    );
    assert!(
        context
            .get_table_impl(&test_helpers::table_rename_name("middle_name"))
            .is_none()
    );
    assert!(
        context
            .get_table_impl(&test_helpers::table_rename_name("before_name"))
            .unwrap()
            .has_column(&crate::names::ColumnName::from("other"))
    );
    let (current_name, current_table) = context.get_table_by_id(original).unwrap();
    assert_eq!(current_name, &test_helpers::table_rename_name("after_name"));
    assert_eq!(current_table.id(), original);
    let replacement = context.get_table_impl(&original_name).unwrap().id();
    assert_ne!(replacement, original);
    assert_eq!(
        context.get_table_by_id(replacement).map(|(name, _)| name),
        Some(&original_name)
    );
    assert_eq!(
        parent.get_table_by_id(original).map(|(name, _)| name),
        Some(&original_name)
    );
    assert!(parent.get_table_by_id(replacement).is_none());
    assert_eq!(
        row_type.row_table_name(&context).unwrap().full_name(),
        current_name
    );
    test_helpers::assert_select(context, "SELECT id FROM after_name")?;
    Ok(())
}

#[test]
fn destination_stays_in_the_bound_schema_and_preserves_quoted_names() -> testresult::TestResult {
    let context = apply_ownership_sql(
        test_helpers::table_rename_context(),
        r#"CREATE TABLE public.before_name(id integer)"#,
    )?
    .into_context();
    let context =
        apply_ownership_sql(context, r#"CREATE TABLE other."After.Name"(other integer)"#)?
            .into_context();
    let mut context = context;
    context.set_search_path(&[SchemaName::from("other"), SchemaName::from("public")]);
    let context =
        apply_ownership_sql(context, r#"ALTER TABLE before_name RENAME TO "After.Name""#)?
            .into_context();
    assert!(
        context
            .get_table_impl(&test_helpers::table_rename_name("After.Name"))
            .is_some()
    );
    assert!(
        context
            .get_table_impl(&crate::names::FullName::with_schema("other", "After.Name"))
            .unwrap()
            .has_column(&crate::names::ColumnName::from("other"))
    );
    test_helpers::assert_select(context, r#"SELECT id FROM public."After.Name""#)?;
    Ok(())
}

#[test]
fn indexes_sequences_and_view_sources_follow_the_renamed_table() -> testresult::TestResult {
    use crate::{
        StringSpan,
        context::{IndexInfoRead, SequenceInfoRead, ViewInfoRead},
        names::TableName,
    };
    let context = apply_ownership_sql(
        test_helpers::table_rename_context(),
        "CREATE TABLE before_name(id integer CONSTRAINT before_name_pkey PRIMARY KEY)",
    )?
    .into_context();
    let context = apply_ownership_sql(
        context,
        "CREATE SEQUENCE before_sequence OWNED BY before_name.id",
    )?
    .into_context();
    let create = "CREATE VIEW preserved AS SELECT id FROM before_name";
    let mut context = context;
    context.set_statement_span(StringSpan::new(12, create.len()));
    let context = apply_ownership_sql(context, create)?.into_context();
    let parent = context.freeze();
    let context = apply_ownership_sql(
        test_helpers::table_rename_child(&parent),
        "ALTER TABLE before_name RENAME TO after_name",
    )?
    .into_context();
    let old = TableName::from(test_helpers::table_rename_name("before_name"));
    let new = TableName::from(test_helpers::table_rename_name("after_name"));
    assert!(context.indexes_for_table(&old).is_empty());
    assert_eq!(context.indexes_for_table(&new).len(), 1);
    assert_eq!(
        context.indexes_for_table(&new)[0].name().name().as_str(),
        "before_name_pkey"
    );
    assert!(context.sequences_owned_by(&old).is_empty());
    assert_eq!(
        context
            .get_sequence_impl(&test_helpers::table_rename_name("before_sequence"))
            .unwrap()
            .owned_by(&context),
        Some(new.full_name())
    );
    let view = context
        .get_view_impl(&test_helpers::table_rename_name("preserved"))
        .unwrap();
    assert!(!view.is_materialized());
    assert!(
        !parent
            .get_view_impl(&test_helpers::table_rename_name("preserved"))
            .unwrap()
            .is_materialized()
    );
    let creation = view.creation_location().expect("original view declaration");
    let original = parent
        .get_view_impl(&test_helpers::table_rename_name("preserved"))
        .unwrap()
        .creation_location()
        .unwrap();
    assert_eq!(creation.source_path(), original.source_path());
    assert_eq!(creation.span(), original.span());
    assert!(view.alter_statements().is_empty());
    let metadata = QueryMetadata::from_statement(&context, &SemAst::select(view.query()))?;
    assert_eq!(
        metadata.relations(),
        &[test_helpers::table_rename_name("after_name")]
    );
    test_helpers::assert_select(context, "SELECT id FROM preserved")?;
    Ok(())
}

#[cfg(feature = "sqlite")]
#[test]
fn sqlite_case_insensitive_rename_survives_layers_and_repeated_renames() -> testresult::TestResult {
    use crate::{context::ViewInfoRead, test_helpers::table_rename_apply_sqlite as apply_sqlite};
    let context = apply_sqlite(
        test_helpers::table_rename_sqlite_context(),
        "CREATE TABLE Before_Name(id INTEGER)",
    )?
    .into_context();
    let context = apply_sqlite(
        context,
        "CREATE VIEW preserved AS SELECT id FROM Before_Name",
    )?
    .into_context();
    let parent = context.freeze();
    let context = apply_sqlite(
        test_helpers::table_rename_child(&parent),
        "ALTER TABLE BEFORE_NAME RENAME TO After_Name",
    )?
    .into_context();
    let old = NamesFullName::with_schema("main", "before_name");
    let new = NamesFullName::with_schema("main", "after_name");
    assert!(context.get_table_impl(&old).is_none());
    assert!(context.get_table_impl(&new).is_some());
    let result = apply_sqlite(context, "SELECT id FROM AFTER_NAME")?;
    assert!(result.context().problems().is_empty());
    let context = apply_sqlite(
        result.into_context(),
        "ALTER TABLE after_name RENAME TO Final_Name",
    )?
    .into_context();
    assert!(context.get_table_impl(&new).is_none());
    assert!(
        context
            .get_table_impl(&crate::names::FullName::with_schema("main", "final_name"))
            .is_some()
    );
    let result = apply_sqlite(context, "SELECT id FROM preserved")?;
    assert!(result.context().problems().is_empty());
    let view = result
        .context()
        .get_view_impl(&NamesFullName::with_schema("main", "preserved"))
        .unwrap();
    assert!(!view.is_materialized());
    let metadata = QueryMetadata::from_statement(result.context(), &SemAst::select(view.query()))?;
    assert_eq!(
        metadata.relations(),
        &[crate::names::FullName::with_schema("main", "final_name")]
    );
    assert!(parent.get_table_impl(&old).is_some());
    let oracle = ::rusqlite::Connection::open_in_memory()?;
    oracle.execute_batch("CREATE TABLE Before_Name(id INTEGER); CREATE VIEW preserved AS SELECT id FROM Before_Name; ALTER TABLE BEFORE_NAME RENAME TO After_Name; ALTER TABLE after_name RENAME TO Final_Name;")?;
    oracle.prepare("SELECT id FROM preserved")?;
    assert_eq!(
        oracle.query_row(
            "SELECT count(*) FROM sqlite_schema WHERE name='Final_Name'",
            [],
            |row| row.get::<_, i64>(0)
        )?,
        1
    );
    Ok(())
}

#[rstest::rstest]
#[case::view("CREATE VIEW before_name AS SELECT id FROM after_name")]
#[case::enumeration("CREATE TYPE before_name AS ENUM ('x')")]
fn old_name_can_be_reused_without_resurrecting_the_table(
    #[case] declaration: &str,
) -> testresult::TestResult {
    let parent = test_helpers::table_layer(false)?.freeze();
    let context = apply_ownership_sql(
        test_helpers::table_rename_child(&parent),
        "ALTER TABLE before_name RENAME TO after_name",
    )?
    .into_context();
    let context = apply_ownership_sql(context, declaration)?.into_context();
    assert!(context.problems().is_empty());
    assert!(
        context
            .get_table_impl(&test_helpers::table_rename_name("before_name"))
            .is_none()
    );
    test_helpers::assert_select(context, "SELECT id FROM after_name")?;
    Ok(())
}

#[test]
fn qualified_foreign_key_and_row_type_consumers_follow_the_target() -> testresult::TestResult {
    use crate::{context::FunctionInfoRead, names::ColumnName};
    let context = apply_ownership_sql(
        test_helpers::table_rename_context(),
        "CREATE TABLE before_name(id integer CONSTRAINT before_key PRIMARY KEY)",
    )?
    .into_context();
    let context = apply_ownership_sql(context, "CREATE TABLE dependent(id integer REFERENCES public.before_name(id), row_value public.before_name)")?.into_context();
    let context = apply_ownership_sql(
        context,
        "CREATE TYPE boxed AS (row_value public.before_name)",
    )?
    .into_context();
    let context = apply_ownership_sql(context, "CREATE FUNCTION retain_row(value public.before_name) RETURNS public.before_name LANGUAGE SQL AS 'SELECT value'")?.into_context();
    assert!(context.problems().is_empty());
    let parent = context.freeze();
    let context = apply_ownership_sql(
        test_helpers::table_rename_child(&parent),
        "ALTER TABLE before_name RENAME TO after_name",
    )?
    .into_context();
    let child = context
        .get_table_impl(&test_helpers::table_rename_name("dependent"))
        .unwrap();
    let column = child.get_column_def(&ColumnName::from("id")).unwrap();
    let fk = column
        .constraints()
        .iter()
        .find_map(ColumnConstraint::as_foreign_key)
        .unwrap();
    assert_eq!(
        fk.primary_key_table(&context).unwrap().full_name(),
        &test_helpers::table_rename_name("after_name")
    );
    assert_eq!(
        child
            .get_column_def(&ColumnName::from("row_value"))
            .unwrap()
            .get_type()
            .unwrap()
            .effective_name(&context),
        Some(&test_helpers::table_rename_name("after_name"))
    );
    let overloads = context
        .get_function_impl(&test_helpers::table_rename_name("retain_row"))
        .unwrap();
    assert_eq!(
        overloads
            .get_at(0)
            .unwrap()
            .ret_type()
            .as_ref()
            .unwrap()
            .effective_name(&context),
        Some(&test_helpers::table_rename_name("after_name"))
    );
    test_helpers::assert_select(context, "SELECT (row_value).id FROM dependent")?;
    Ok(())
}

#[test]
fn trigger_and_rule_identities_follow_the_owning_table() -> testresult::TestResult {
    use crate::{
        context::{RuleInfoRead, TriggerInfoRead},
        sem::{RuleIdentity, TriggerIdentity},
    };
    let context = test_helpers::table_layer(false)?;
    let context = apply_ownership_sql(context, "CREATE FUNCTION audit_function() RETURNS trigger LANGUAGE plpgsql AS 'BEGIN RETURN NEW; END'")?.into_context();
    let context = apply_ownership_sql(context, "CREATE TRIGGER audit AFTER INSERT ON before_name FOR EACH ROW EXECUTE FUNCTION audit_function()")?.into_context();
    let context = apply_ownership_sql(
        context,
        "CREATE RULE audit_rule AS ON INSERT TO before_name DO ALSO NOTHING",
    )?
    .into_context();
    assert!(context.problems().is_empty());
    let parent = context.freeze();
    let context = apply_ownership_sql(
        test_helpers::table_rename_child(&parent),
        "ALTER TABLE before_name RENAME TO after_name",
    )?
    .into_context();
    let old = test_helpers::table_rename_name("before_name");
    let new = test_helpers::table_rename_name("after_name");
    let trigger_name = test_helpers::table_rename_name("audit");
    assert!(
        context
            .trigger(&TriggerIdentity::postgres(&old, &trigger_name))
            .is_none()
    );
    assert_eq!(
        context
            .trigger(&TriggerIdentity::postgres(&new, &trigger_name))
            .unwrap()
            .target(&context),
        Some(&new)
    );
    assert!(
        context
            .rule(&RuleIdentity::new(&old, "audit_rule"))
            .is_none()
    );
    let rule = context
        .rule(&RuleIdentity::new(&new, "audit_rule"))
        .unwrap();
    assert_eq!(rule.target(&context), Some(&new));
    assert_eq!(
        rule.dependencies().tables(),
        &[context.get_table_impl(&new).unwrap().id()]
    );
    assert!(
        parent
            .trigger(&TriggerIdentity::postgres(&old, &trigger_name))
            .is_some()
    );
    Ok(())
}

#[test]
fn ownership_follows_the_table_without_resurrecting_the_old_identity() -> testresult::TestResult {
    use crate::{ast::ObjectKind, context::OwnershipInfoRead};
    let context = apply_ownership_sql(
        test_helpers::table_layer(false)?,
        "ALTER TABLE before_name OWNER TO CURRENT_USER",
    )?
    .into_context();
    let parent = context.freeze();
    let context = apply_ownership_sql(
        test_helpers::table_rename_child(&parent),
        "ALTER TABLE before_name RENAME TO after_name",
    )?
    .into_context();
    assert!(
        context
            .ownership_definitions(
                ObjectKind::TABLE,
                &test_helpers::table_rename_name("before_name")
            )
            .is_empty()
    );
    assert!(
        context
            .ownership_definitions(
                ObjectKind::TYPE,
                &test_helpers::table_rename_name("before_name")
            )
            .is_empty()
    );
    assert!(
        context
            .get_table_impl(&test_helpers::table_rename_name("after_name"))
            .unwrap()
            .owner()
            .is_some()
    );
    assert_eq!(
        context
            .ownership_definitions(
                ObjectKind::TABLE,
                &test_helpers::table_rename_name("after_name")
            )
            .len(),
        1
    );
    assert_eq!(
        parent
            .ownership_definitions(
                ObjectKind::TABLE,
                &test_helpers::table_rename_name("before_name")
            )
            .len(),
        1
    );
    Ok(())
}

#[test]
fn set_schema_preserves_table_identity_across_name_reuse() -> testresult::TestResult {
    use crate::names::FullName;
    let context = test_helpers::table_layer(true)?;
    let old = test_helpers::table_rename_name("before_name");
    let new = FullName::with_schema("archive", "before_name");
    let id = context.get_table_impl(&old).unwrap().id();
    let row = context.type_id_impl(&old).unwrap();
    let context = apply_ownership_sql(context, "CREATE SCHEMA archive")?.into_context();
    let context =
        apply_ownership_sql(context, "ALTER TABLE public.before_name SET SCHEMA archive")?
            .into_context();
    assert!(context.get_table_impl(&old).is_none());
    assert_eq!(context.get_table_by_id(id).unwrap().0, &new);
    assert_eq!(context.type_id_impl(&new), Some(row));
    assert_eq!(context.type_id_impl(&old), None);
    let context = apply_ownership_sql(context, "CREATE TABLE public.before_name(other integer)")?
        .into_context();
    assert_ne!(context.get_table_impl(&old).unwrap().id(), id);
    assert_eq!(context.get_table_impl(&new).unwrap().id(), id);
    test_helpers::assert_select(context, "SELECT id FROM archive.before_name")?;
    Ok(())
}

#[test]
fn set_schema_moves_owned_objects_and_keeps_default_references() -> testresult::TestResult {
    use crate::{
        context::{IndexInfoRead, SequenceInfoRead},
        names::FullName,
        test_helpers,
    };

    let mut context = test_helpers::serial_context();
    for sql in [
        "CREATE SCHEMA archive",
        "CREATE SEQUENCE public.free",
        "CREATE TABLE public.t(i serial CONSTRAINT t_pkey PRIMARY KEY, j integer GENERATED ALWAYS AS IDENTITY,
         k integer, l bigint DEFAULT nextval('public.free'))",
        "CREATE SEQUENCE public.owned OWNED BY public.t.k",
        "CREATE INDEX ix ON public.t(k)",
    ] {
        context = apply_ownership_sql(context, sql)?.into_context();
    }
    let parent = context.freeze();
    let context = apply_ownership_sql(
        test_helpers::table_rename_child(&parent),
        "ALTER TABLE t SET SCHEMA archive",
    )?
    .into_context();
    for local in ["t_i_seq", "t_j_seq", "owned"] {
        let old = test_helpers::table_rename_name(local);
        let new = FullName::with_schema("archive", local);
        let id = parent.get_sequence_impl(&old).unwrap().id();
        assert!(context.get_sequence_impl(&old).is_none());
        assert_eq!(context.get_sequence_impl(&new).unwrap().id(), id);
        assert_eq!(context.get_sequence_by_id(id).unwrap().0, &new);
    }
    for local in ["ix", "t_pkey"] {
        let old = test_helpers::table_rename_name(local);
        let new = FullName::with_schema("archive", local);
        let id = parent.get_index_impl(&old).unwrap().id();
        assert!(context.get_index_impl(&old).is_none());
        assert_eq!(context.get_index_impl(&new).unwrap().id(), id);
        assert_eq!(context.get_index_by_id(id).unwrap().id(), id);
    }
    assert!(
        context
            .get_sequence_impl(&test_helpers::table_rename_name("free"))
            .is_some()
    );
    let row = parent
        .type_id_impl(&test_helpers::table_rename_name("t"))
        .unwrap();
    assert_eq!(
        context.generated_array_name_impl(row),
        Some(&FullName::with_schema("archive", "_t"))
    );
    assert!(
        context
            .array_type_by_catalog_name(&test_helpers::table_rename_name("_t"))
            .is_none()
    );
    Ok(())
}

#[rstest::rstest]
#[case::index("CREATE TABLE archive.t_pkey(a integer)")]
#[case::sequence("CREATE TABLE archive.t_i_seq(a integer)")]
#[case::array("CREATE TYPE archive._t AS ENUM ('x')")]
#[case::row("CREATE TYPE archive.t AS ENUM ('x')")]
fn set_schema_rejection_preserves_all_bindings(#[case] blocker: &str) -> testresult::TestResult {
    use crate::context::{IndexInfoRead, SequenceInfoRead};

    let mut context = test_helpers::serial_context();
    for sql in [
        "CREATE SCHEMA archive",
        "CREATE TABLE t(i serial CONSTRAINT t_pkey PRIMARY KEY)",
        blocker,
    ] {
        context = apply_ownership_sql(context, sql)?.into_context();
    }
    let old = test_helpers::table_rename_name("t");
    let table = context.get_table_impl(&old).unwrap().id();
    let index = context
        .get_index_impl(&test_helpers::table_rename_name("t_pkey"))
        .unwrap()
        .id();
    let sequence = context
        .get_sequence_impl(&test_helpers::table_rename_name("t_i_seq"))
        .unwrap()
        .id();
    let count = context.problems().len();
    let result = apply_ownership_sql(context, "ALTER TABLE t SET SCHEMA archive")?;
    assert!(
        result
            .ast()
            .alter_table_statement()
            .unwrap()
            .validate_analysis()
            .is_err()
    );
    let context = result.into_context();
    assert_eq!(context.problems().len(), count + 1);
    let definition = context.get_table_impl(&old).unwrap();
    assert_eq!(definition.id(), table);
    assert!(definition.alter_statements().is_empty());
    assert_eq!(
        context
            .get_index_impl(&test_helpers::table_rename_name("t_pkey"))
            .unwrap()
            .id(),
        index
    );
    assert_eq!(
        context.get_sequence_by_id(sequence).unwrap().0,
        &test_helpers::table_rename_name("t_i_seq")
    );
    test_helpers::assert_select(context, "SELECT i FROM public.t")?;
    Ok(())
}

#[rstest::rstest]
#[case::row("_t", "t")]
// PostgreSQL truncates both generated names to an underscore and the first 62 bytes.
#[case::array(
    "abcdefghijklmnopqrstuvwxyzabcdefghijklmnopqrstuvwxyz0123456789a",
    "abcdefghijklmnopqrstuvwxyzabcdefghijklmnopqrstuvwxyz0123456789b"
)]
fn set_schema_preserves_occupied_array_alias(
    #[case] moving: &str,
    #[case] existing: &str,
) -> testresult::TestResult {
    use crate::{names::FullName, test_helpers::postgres};

    let context = postgres(&format!(
        "CREATE SCHEMA archive; CREATE TABLE archive.{existing}(i integer);
         CREATE TABLE public.{moving}(i integer);"
    ))?;
    let original = test_helpers::table_rename_name(moving);
    let destination = FullName::with_schema("archive", moving);
    let table = context.get_table_impl(&original).unwrap().id();
    let element = context
        .type_id_impl(&FullName::with_schema("archive", existing))
        .unwrap();
    let occupied = context.generated_array_name_impl(element).unwrap().clone();
    let binding = context.array_type_by_catalog_name(&occupied).unwrap();
    let result = apply_ownership_sql(
        context,
        &format!("ALTER TABLE public.{moving} SET SCHEMA archive"),
    )?;
    assert!(
        result
            .ast()
            .alter_table_statement()
            .unwrap()
            .validate_analysis()
            .is_err()
    );
    let context = result.into_context();
    assert_eq!(context.problems().len(), 1);
    assert_eq!(context.get_table_by_id(table).unwrap().0, &original);
    assert!(context.get_table_impl(&destination).is_none());
    assert_eq!(context.array_type_by_catalog_name(&occupied), Some(binding));
    Ok(())
}

#[test]
fn set_schema_transfers_namespace_dependencies() -> testresult::TestResult {
    use crate::{
        context::{
            IndexInfoRead, OwnershipInfoRead, SequenceInfoRead, dependency::DependencyIdentity,
        },
        names::{ColumnName, FullName},
        test_helpers::{apply, postgres},
    };

    let context = postgres(
        "CREATE SCHEMA src; CREATE SCHEMA dst;
         CREATE TABLE src.t(i integer);
         CREATE INDEX ix ON src.t(i);
         CREATE SEQUENCE src.s OWNED BY src.t.i;
         ALTER TABLE src.t SET SCHEMA dst;",
    )?;
    let table = FullName::with_schema("dst", "t");
    let index = FullName::with_schema("dst", "ix");
    let sequence = FullName::with_schema("dst", "s");
    let id = context.get_table_impl(&table).unwrap().id();
    let ix = context.get_index_impl(&index).unwrap().id();
    let seq = context.get_sequence_impl(&sequence).unwrap().id();
    let row = context.type_id_impl(&table).unwrap();
    let array = context.generated_array_name_impl(row).unwrap().clone();
    let owned = DependencyIdentity::Sequence(seq);
    let owner = DependencyIdentity::TableColumn(id, ColumnName::from("i"));
    assert!(context.dependency_targets(&owned).contains(&owner));
    for object in [DependencyIdentity::Table(id), owned] {
        let targets = context.dependency_targets(&object);
        assert!(targets.contains(&DependencyIdentity::Schema("dst".into())));
        assert!(!targets.contains(&DependencyIdentity::Schema("src".into())));
    }
    let context = apply(context, "DROP SCHEMA src CASCADE")?;
    assert!(context.problems().is_empty(), "{:?}", context.problems());
    assert!(context.schema_definition("src").is_none());
    assert_eq!(context.get_table_by_id(id).unwrap().0, &table);
    assert_eq!(context.index_name_by_id(ix), Some(&index));
    assert_eq!(context.get_sequence_by_id(seq).unwrap().0, &sequence);
    assert_eq!(context.type_id_impl(&table), Some(row));
    assert!(context.array_type_by_catalog_name(&array).is_some());
    let context = apply(context, "DROP SCHEMA dst CASCADE")?;
    assert!(context.problems().is_empty(), "{:?}", context.problems());
    assert!(context.schema_definition("dst").is_none());
    assert!(context.get_table_by_id(id).is_none());
    assert!(context.get_sequence_by_id(seq).is_none());
    assert!(context.type_id_impl(&table).is_none());
    assert!(context.array_type_by_catalog_name(&array).is_none());
    assert!(context.get_index_impl(&index).is_none());
    Ok(())
}

#[rstest::rstest]
#[case::inheritance(
    "CREATE TABLE src.p(i integer); CREATE TABLE src.c() INHERITS (src.p);",
    false
)]
#[case::partition(
    "CREATE TABLE src.p(i integer) PARTITION BY RANGE(i); CREATE TABLE src.c PARTITION OF src.p DEFAULT;",
    true
)]
fn set_schema_preserves_children(
    #[case] ddl: &str,
    #[case] partition: bool,
) -> testresult::TestResult {
    use crate::{
        context::dependency::DependencyIdentity,
        names::FullName,
        test_helpers::{apply, postgres},
    };

    let context = postgres(&format!("CREATE SCHEMA src; CREATE SCHEMA dst; {ddl}"))?;
    let old = FullName::with_schema("src", "p");
    let new = FullName::with_schema("dst", "p");
    let child = FullName::with_schema("src", "c");
    let parent_id = context.get_table_impl(&old).unwrap().id();
    let child_id = context.get_table_impl(&child).unwrap().id();
    let context = apply(context, "ALTER TABLE src.p SET SCHEMA dst")?;
    assert!(context.problems().is_empty(), "{:?}", context.problems());
    assert!(context.get_table_impl(&old).is_none());
    assert_eq!(context.get_table_impl(&new).unwrap().id(), parent_id);
    assert_eq!(context.get_table_by_id(child_id).unwrap().0, &child);
    assert!(
        context
            .get_table_impl(&FullName::with_schema("dst", "c"))
            .is_none()
    );
    let parent = DependencyIdentity::Table(parent_id);
    let definition = context.get_table_impl(&child).unwrap();
    assert_eq!(definition.id(), child_id);
    assert_eq!(definition.parents(), std::slice::from_ref(&parent));
    let children = if partition {
        assert_eq!(definition.partition_parent(), Some(&parent));
        context.partition_children(&parent)
    } else {
        context.inheritance_children(&parent)
    };
    assert_eq!(children, [DependencyIdentity::Table(child_id)]);
    Ok(())
}

#[test]
fn set_schema_uses_current_index_key_in_a_frozen_catalog() -> testresult::TestResult {
    use crate::{
        context::IndexInfoRead,
        names::FullName,
        test_helpers::{apply, postgres, schema_creation_child as child},
    };

    let parent = postgres(
        "CREATE SCHEMA src; CREATE SCHEMA middle; CREATE SCHEMA dst;
         CREATE TABLE src.t(i integer); CREATE INDEX ix ON src.t(i);
         ALTER TABLE src.t SET SCHEMA middle;",
    )?
    .freeze();
    let declared = FullName::with_schema("src", "ix");
    let current = FullName::with_schema("middle", "ix");
    let destination = FullName::with_schema("dst", "ix");
    let index = parent.get_index_impl(&current).unwrap().id();
    let table_id = parent
        .get_table_impl(&FullName::with_schema("middle", "t"))
        .unwrap()
        .id();
    let inherited = child(parent.clone());
    assert!(inherited.get_index_impl(&declared).is_none());
    let reused = apply(
        child(parent.clone()),
        "CREATE TABLE src.replacement(i integer); CREATE INDEX ix ON src.replacement(i);",
    )?;
    assert!(reused.problems().is_empty());
    let replacement = reused.get_index_impl(&declared).unwrap().id();
    assert_ne!(index, replacement);
    for layer in [&inherited, &reused] {
        assert_eq!(layer.index_name_by_id(index), Some(&current));
        assert_eq!(layer.get_index_by_id(index).unwrap().name(), &declared);
        let indexes = layer.indexes_for_table_id(table_id);
        assert_eq!(indexes.len(), 1);
        assert_eq!(indexes[0].id(), index);
    }
    let context = apply(
        child(reused.freeze()),
        "ALTER TABLE middle.t SET SCHEMA dst",
    )?;
    assert!(context.problems().is_empty(), "{:?}", context.problems());
    assert_eq!(parent.index_name_by_id(index), Some(&current));
    assert_eq!(context.index_name_by_id(index), Some(&destination));
    assert_eq!(
        context.get_index_impl(&destination).unwrap().name(),
        &declared
    );
    assert_eq!(context.get_index_impl(&declared).unwrap().id(), replacement);
    assert!(context.get_index_impl(&current).is_none());
    let table = context
        .get_table_impl(&FullName::with_schema("dst", "t"))
        .unwrap();
    let indexes = context.indexes_for_table_id(table.id());
    assert_eq!(indexes.len(), 1);
    assert_eq!(indexes[0].id(), index);
    Ok(())
}

#[test]
fn returning_to_vacated_names_restores_row_type_and_constraint_bindings() -> testresult::TestResult
{
    use crate::{
        names::FullName,
        test_helpers::{apply, postgres, schema_creation_child as child},
    };
    let parent = postgres(
        "CREATE SCHEMA archive;
        CREATE TABLE public.t(id integer CONSTRAINT shared CHECK (id IS NOT NULL));
        CREATE TABLE public.other(id integer, CONSTRAINT shared CHECK (id IS NOT NULL))",
    )?
    .freeze();
    let key = FullName::with_schema("public", "t");
    let other = FullName::with_schema("public", "other");
    let row = parent.type_id_impl(&key).unwrap();
    assert!(parent.constraint_name_exists_in_namespace(&other, "shared"));
    let renamed = apply(
        child(parent.clone()),
        "ALTER TABLE public.t RENAME TO u; ALTER TABLE public.u RENAME TO t",
    )?;
    assert_eq!(renamed.type_id_impl(&key), Some(row));
    assert!(renamed.type_declaration_impl(row).is_some());
    let moved = apply(renamed, "ALTER TABLE public.t SET SCHEMA archive")?;
    assert!(!moved.constraint_name_exists_in_namespace(&other, "shared"));
    assert!(moved.constraint_name_exists_in_namespace(
        &FullName::with_schema("archive", "another"),
        "shared"
    ));
    let restored = apply(moved, "ALTER TABLE archive.t SET SCHEMA public")?;
    assert_eq!(restored.type_id_impl(&key), Some(row));
    assert!(restored.type_declaration_impl(row).is_some());
    assert!(restored.constraint_name_exists_in_namespace(&other, "shared"));
    let dropped = apply(restored, "DROP TABLE public.t")?;
    assert!(!dropped.constraint_name_exists_in_namespace(&other, "shared"));
    assert!(parent.constraint_name_exists_in_namespace(&other, "shared"));
    Ok(())
}

#[test]
fn type_rename_reaches_scalar_and_array_column_owners() -> testresult::TestResult {
    use crate::{context::dependency::DependencyIdentity, names::FullName, test_helpers::postgres};
    let context = postgres(
        "CREATE TYPE public.mood AS ENUM ('happy');
        CREATE TABLE public.scalar_owner (v public.mood);
        CREATE TABLE public.array_owner (v public.mood[])",
    )?;
    let affected =
        DependencyIdentity::affected_relations(&context, &FullName::with_schema("public", "mood"));
    for name in ["scalar_owner", "array_owner"] {
        assert!(
            affected.contains(&FullName::with_schema("public", name)),
            "{affected:?}"
        );
    }
    Ok(())
}
