use std::os::unix::fs::PermissionsExt;

pub(crate) fn empty_query_tools() -> ::tempfile::TempDir {
    let tools = expand_tools(true);
    std::fs::write(
        tools.path().join("sqlfun.develop.sql"),
        "-- extraction configuration\n",
    )
    .unwrap();
    std::fs::write(
        tools.path().join("cargo"),
        "#!/bin/sh\necho 'fn unrelated() {}'\n",
    )
    .unwrap();
    std::fs::write(
        tools.path().join("selected.develop.lock"),
        "malformed lockfile sentinel",
    )
    .unwrap();
    std::fs::write(
        tools.path().join("Cargo.toml"),
        r#"
[package.metadata.database.selected]
engine = "PostgreSQL"
dialect = "postgres"
version = "17"
connector = "tokio-postgres"
search_path = ["public"]
"#,
    )
    .unwrap();
    tools
}

pub(crate) fn expand_tools(executable: bool) -> ::tempfile::TempDir {
    let tools = ::tempfile::tempdir().unwrap();
    std::fs::write(
        tools.path().join("Cargo.toml"),
        r#"[package.metadata.database.default]
engine = "PostgreSQL"
dialect = "postgres"
version = "17"
connector = "tokio-postgres"
"#,
    )
    .unwrap();
    std::fs::write(tools.path().join("sqlfun.develop.sql"), "-- schema\n").unwrap();
    for name in ["cargo", "cargo-expand"] {
        let path = tools.path().join(name);
        std::fs::write(&path, "#!/bin/sh\nexit 17\n").unwrap();
        let mode = if name == "cargo-expand" && !executable {
            0o644
        } else {
            0o755
        };
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(mode)).unwrap();
    }
    tools
}
