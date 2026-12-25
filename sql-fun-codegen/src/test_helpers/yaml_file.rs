pub(crate) fn yaml_file(malformed: bool) -> testresult::TestResult<::tempfile::NamedTempFile> {
    let file = ::tempfile::NamedTempFile::with_suffix(".yaml")?;
    let text = if malformed {
        "original: [unfinished"
    } else {
        r"original: &original
  count: 3
  enabled: true
alias: *original
"
    };
    std::fs::write(file.path(), text)?;
    Ok(file)
}
