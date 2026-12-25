use crate::{PlaceholderedSql, cte_catalog::ResolvedCteCatalog, test_helpers};
#[rstest::rstest]
#[case::plain(&[])]
#[case::dependencies(&[("z_dependency", "select ${shared:int} as id"), ("a_visible", "select id from z_dependency")])]
fn full_identity_survives_query_and_dependencies_round_trip(#[case] ctes: &[(&str, &str)]) {
    let base = PlaceholderedSql::from_query("select ${shared:int}, ${base:text} from a_visible");
    let catalog = test_helpers::fingerprint_catalog(ctes, "library::definition");
    let recovered = PlaceholderedSql::from_query(&base.encode());
    let restored: ResolvedCteCatalog =
        ::serde_json::from_str(&::serde_json::to_string(&catalog).unwrap()).unwrap();
    assert_eq!(
        catalog.finger_print(&base).unwrap(),
        restored.finger_print(&recovered).unwrap()
    );
}

#[rstest::rstest]
#[case::base_sql("select ${id:int}, 2", &[("first", "select ${id:int}"), ("second", "select 2")], "definition")]
#[case::base_hint("select ${id:text}", &[("first", "select ${id:int}"), ("second", "select 2")], "definition")]
#[case::cte_sql("select ${id:int}", &[("first", "select ${id:int}, 1"), ("second", "select 2")], "definition")]
#[case::alias("select ${id:int}", &[("renamed", "select ${id:int}"), ("second", "select 2")], "definition")]
#[case::order("select ${id:int}", &[("second", "select 2"), ("first", "select ${id:int}")], "definition")]
#[case::binding_metadata("select ${id:int}", &[("first", "select ${id:int}"), ("second", "select 2")], "other_definition")]
fn full_identity_changes_with_each_input(
    #[case] sql: &str,
    #[case] ctes: &[(&str, &str)],
    #[case] definition: &str,
) {
    let base = PlaceholderedSql::from_query("select ${id:int}");
    let original = test_helpers::fingerprint_catalog(
        &[("first", "select ${id:int}"), ("second", "select 2")],
        "definition",
    );
    let changed = test_helpers::fingerprint_catalog(ctes, definition);
    assert_ne!(
        original.finger_print(&base).unwrap(),
        changed
            .finger_print(&PlaceholderedSql::from_query(sql))
            .unwrap()
    );
}
