use crate::{
    CteCatalog,
    test_helpers::{TestProjectDir, write_cte_catalog_toml},
};

pub(crate) fn resolution_catalog<'a>(
    project: &TestProjectDir,
) -> Result<CteCatalog<'a>, Box<dyn std::error::Error>> {
    let path = write_cte_catalog_toml(
        project,
        "cte/catalog.toml",
        r#"
[cte.shared]
query = "select ${id:int} as id"
[cte.other]
query = "select ${id:int} as id"
[cte.left]
query = "select * from shared"
with = [{cte_name = "shared", alias = "shared"}, {cte_name = "shared", alias = "shared"}]
[cte.right]
query = "select * from shared"
with = [{cte_name = "shared", alias = "shared"}]
[cte.conflicting]
query = "select * from shared"
with = [{cte_name = "other", alias = "shared"}]
"#,
    )?;
    let mut catalog = CteCatalog::default();
    catalog.load_from(&path)?;
    catalog.validate()?;
    Ok(catalog)
}
