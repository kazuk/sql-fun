use crate::{
    ast::Dialect,
    context::{
        BaseContext, BaseParseContext, ConflictMasters, ParseContext, SchemaFileContext,
        SearchPathWrite,
    },
    names::SchemaName,
    sem::{AnalysisError, PgBuiltInType, TypeDefinition},
    test_helpers::{TestParseContext, schema_creation},
};
use ::serde_json::Value;

pub(crate) fn base_without_masters(
    dialect: Dialect,
) -> Result<BaseContext, Box<dyn std::error::Error>> {
    let directory = ::tempfile::tempdir()?;
    empty_base(directory.path(), dialect)
}

fn empty_base(
    directory: &std::path::Path,
    dialect: Dialect,
) -> Result<BaseContext, Box<dyn std::error::Error>> {
    for file in ["pg_type.json", "functions.json", "func_detail.json"] {
        std::fs::write(directory.join(file), "[]")?;
    }
    for file in [
        "binary_op.json",
        "left_unary_op.json",
        "right_unary_op.json",
        "casts.json",
    ] {
        std::fs::write(directory.join(file), "{}")?;
    }
    std::fs::write(
        directory.join("binary_op.json"),
        r#"{"+": [{"left":"int4", "right":"int4", "result":"int4", "strict":true,
                    "settings":{"restriction":null,"join":null,"join_arity":null,
                        "commutator":null,"negator":null,"hashes":false,"merges":false}}]}"#,
    )?;
    let args = ::sql_fun_core::SqlFunArgs::builder(&std::collections::HashMap::new())?
        .builtin_schema_dir(directory)
        .build()?;
    let metadata = TestParseContext::default().with_dialect(dialect);
    Ok(BaseContext::new(
        &args,
        BaseParseContext::metadata(&metadata),
    )?)
}

pub(crate) struct Masters {
    directory: ::tempfile::TempDir,
    collations: Value,
    classes: Value,
    defect: Option<String>,
}

impl Masters {
    pub(crate) fn new() -> Self {
        let collation = |name: &str, provider: &str| {
            ::serde_json::json!({"schema":"pg_catalog", "name": name, "encoding":-1,
            "provider":provider, "deterministic":true, "collate":null, "ctype":null, "locale":null, "icu_rules":null, "version":null})
        };
        let class = |method: &str| {
            ::serde_json::json!({"schema":"public", "name":"ops", "access_method":method,
            "family":{"schema":"outside", "name":"family", "access_method":method},
            "input_type":{"schema":"outside", "name":"a_type"}, "default":true, "key_type":null})
        };
        Self {
            directory: ::tempfile::tempdir().unwrap(),
            collations: ::serde_json::json!({"database":{"encoding":6,"encoding_name":"UTF8","provider":"c","collate":"C","ctype":"C", "locale":null,"icu_rules":null,"version":null,
                "default_collation":{"schema":"pg_catalog","name":"default","encoding":-1}},
                "collations":[collation("default", "d"), collation("C", "c")]}),
            classes: ::serde_json::json!([class("btree"), class("hash")]),
            defect: None,
        }
    }
    pub(crate) fn set_encoding(&mut self, encoding: i32) {
        self.collations["database"]["encoding"] = encoding.into();
    }
    pub(crate) fn add_collation(
        &mut self,
        schema: &str,
        name: &str,
        encoding: i32,
        provider: &str,
    ) {
        let mut value = self.collations["collations"][1].clone();
        value["schema"] = schema.into();
        value["name"] = name.into();
        value["encoding"] = encoding.into();
        value["provider"] = provider.into();
        self.collations["collations"]
            .as_array_mut()
            .unwrap()
            .push(value);
    }
    pub(crate) fn corrupt(&mut self, defect: &str) {
        match defect {
            "duplicate_collation" => {
                let value = self.collations["collations"][0].clone();
                self.collations["collations"]
                    .as_array_mut()
                    .unwrap()
                    .push(value);
            }
            "duplicate_class" => {
                let value = self.classes[0].clone();
                self.classes.as_array_mut().unwrap().push(value);
            }
            "empty_classes" => self.classes = ::serde_json::json!([]),
            "encoding" => self.collations["database"]["encoding"] = 35.into(),
            "default_identity" => {
                self.collations["database"]["default_collation"]["name"] = "absent".into()
            }
            "default_provider" => self.collations["collations"][0]["provider"] = "c".into(),
            "family_method" => self.classes[0]["family"]["access_method"] = "gin".into(),
            "malformed" | "missing" => self.defect = Some(defect.to_owned()),
            _ => panic!("unknown fixture defect"),
        }
    }
    fn write_files(&self) {
        let collations = self.directory.path().join("collations.json");
        let classes = self.directory.path().join("operator_classes.json");
        std::fs::write(&collations, self.collations.to_string()).unwrap();
        std::fs::write(&classes, self.classes.to_string()).unwrap();
        if self.defect.as_deref() == Some("malformed") {
            std::fs::write(&classes, "[").unwrap();
        }
        if self.defect.as_deref() == Some("missing") {
            std::fs::remove_file(&collations).unwrap();
        }
    }
    pub(crate) fn load(&self) -> Result<ConflictMasters, AnalysisError> {
        self.write_files();
        ConflictMasters::load(
            &self.directory.path().join("collations.json"),
            &self.directory.path().join("operator_classes.json"),
        )
    }
    pub(crate) fn empty_postgres_base(&self) -> Result<BaseContext, Box<dyn std::error::Error>> {
        self.write_files();
        std::fs::write(self.directory.path().join("operator_families.json"), "[]")?;
        empty_base(self.directory.path(), Dialect::postgres())
    }
    pub(crate) fn context(&self) -> TestParseContext {
        let mut context = TestParseContext::default();
        context.set_conflict_masters(&self.load().unwrap());
        SearchPathWrite::set_search_path(&mut context, &[SchemaName::from("public")]);
        context
    }
}

pub(crate) fn collation_removal_context() -> SchemaFileContext {
    let mut masters = Masters::new();
    masters.add_collation("public", "locale_probe", -1, "c");
    masters.add_collation("other", "locale_probe", -1, "c");
    let mut builtin = masters.context();
    builtin.setup_type(PgBuiltInType::int4());
    let text = PgBuiltInType::text();
    builtin.setup_type(text.clone());
    let text_name = text.full_name().unwrap();
    builtin.set_get_type_impl_result(text_name, &TypeDefinition::builtin(text_name, Some(true)));
    let mut context = schema_creation::child(builtin.freeze());
    context.set_search_path(&[SchemaName::from("public"), SchemaName::from("other")]);
    schema_creation::apply(context, "CREATE SCHEMA other;").expect("collation fixture schema")
}
