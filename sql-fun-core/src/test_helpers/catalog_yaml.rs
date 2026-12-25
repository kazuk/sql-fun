pub(crate) fn catalog_yaml(malformed: bool) -> testresult::TestResult<::tempfile::NamedTempFile> {
    let file = ::tempfile::NamedTempFile::with_suffix(".yaml")?;
    let text = if malformed {
        "cte: [unfinished"
    } else {
        r"cte:
  users: &users
    query: |
      SELECT id
      FROM users
  alias: *users
"
    };
    std::fs::write(file.path(), text)?;
    Ok(file)
}
