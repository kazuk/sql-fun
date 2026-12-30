use crate::{SelectionResult, process::command};

pub(super) fn git(args: &[&str]) -> SelectionResult<String> {
    String::from_utf8(command("git", args)?).map_err(|e| e.to_string())
}

pub(super) fn revision(value: &str) -> SelectionResult<String> {
    Ok(
        git(&["rev-parse", "--verify", &format!("{value}^{{commit}}")])?
            .trim()
            .to_owned(),
    )
}

#[derive(Clone)]
pub(super) struct Change {
    old: String,
    new: String,
    kind: String,
}

impl Change {
    pub(super) fn old_path(&self) -> &str {
        &self.old
    }
    pub(super) fn new_path(&self) -> &str {
        &self.new
    }
    pub(super) fn status(&self) -> &str {
        &self.kind
    }
}

pub(super) fn changes(base: &str, head: &str) -> SelectionResult<Vec<Change>> {
    let bytes = command(
        "git",
        [
            "diff",
            "--name-status",
            "-z",
            "--find-renames",
            base,
            head,
            "--",
        ],
    )?;
    let text = String::from_utf8(bytes).map_err(|e| e.to_string())?;
    let mut fields = text.split_terminator('\0');
    let mut result = Vec::new();
    while let Some(kind) = fields.next() {
        let first = fields.next().ok_or("missing diff path")?.to_owned();
        let second = if kind.starts_with('R') || kind.starts_with('C') {
            fields.next().ok_or("missing rename path")?.to_owned()
        } else {
            first.clone()
        };
        result.push(Change {
            old: first,
            new: second,
            kind: kind.to_owned(),
        });
    }
    Ok(result)
}

#[derive(Clone)]
pub(super) struct Ranges {
    old: Vec<(usize, usize)>,
    new: Vec<(usize, usize)>,
    old_boundaries: Vec<usize>,
    new_boundaries: Vec<usize>,
    ambiguous_patch: bool,
}

impl Ranges {
    pub(super) fn is_ambiguous(&self) -> bool {
        self.ambiguous_patch
    }
    pub(super) fn old(&self) -> &[(usize, usize)] {
        &self.old
    }
    pub(super) fn head_lines(&self) -> &[(usize, usize)] {
        &self.new
    }
    pub(super) fn mark_renamed(&mut self) {
        self.old.push((1, usize::MAX));
        self.new.push((1, usize::MAX));
    }
    pub(super) fn old_boundaries(&self) -> &[usize] {
        &self.old_boundaries
    }
    pub(super) fn head_boundaries(&self) -> &[usize] {
        &self.new_boundaries
    }
    pub(super) fn add_old_anchors(&mut self, anchors: Vec<usize>) {
        self.old
            .extend(anchors.into_iter().map(|anchor| (anchor, anchor)));
    }
    pub(super) fn add_head_anchors(&mut self, anchors: Vec<usize>) {
        self.new
            .extend(anchors.into_iter().map(|anchor| (anchor, anchor)));
    }
}

fn extent(value: &str) -> Option<(usize, usize)> {
    let (first, count) = value[1..].split_once(',').unwrap_or((&value[1..], "1"));
    let start: usize = first.parse().ok()?;
    let count: usize = count.parse().ok()?;
    if count == 0 {
        None
    } else {
        Some((start, start + count - 1))
    }
}

#[cfg(test)]
mod test_extent {
    use crate::git::extent;

    #[test]
    fn distinguishes_changed_lines_from_empty_boundaries() {
        assert_eq!(extent("-12,0"), None);
        assert_eq!(extent("+12,1"), Some((12, 12)));
        assert_eq!(extent("-7,3"), Some((7, 9)));
    }
}

pub(super) fn ranges(base: &str, head: &str, change: &Change) -> SelectionResult<Ranges> {
    let patch = git(&[
        "diff",
        "--no-ext-diff",
        "--no-color",
        "--unified=0",
        "--find-renames",
        base,
        head,
        "--",
        &change.old,
        &change.new,
    ])?;
    let mut result = Ranges {
        old: Vec::new(),
        new: Vec::new(),
        old_boundaries: Vec::new(),
        new_boundaries: Vec::new(),
        ambiguous_patch: patch
            .lines()
            .filter(|line| line.starts_with("diff --git "))
            .count()
            > 1,
    };
    for line in patch.lines().filter(|line| line.starts_with("@@ ")) {
        let mut parts = line.split_whitespace().skip(1);
        let old = parts.next().ok_or("bad old hunk")?;
        let new = parts.next().ok_or("bad new hunk")?;
        if let Some(range) = extent(old) {
            result.old.push(range);
        } else if let Some(anchor) = old[1..].split(',').next().and_then(|s| s.parse().ok()) {
            result.old_boundaries.push(anchor);
        }
        if let Some(range) = extent(new) {
            result.new.push(range);
        } else if let Some(anchor) = new[1..].split(',').next().and_then(|s| s.parse().ok()) {
            result.new_boundaries.push(anchor);
        }
    }
    Ok(result)
}

pub(super) fn overlaps(start: usize, end: usize, ranges: &[(usize, usize)]) -> bool {
    ranges.iter().any(|(a, b)| start <= *b && *a <= end)
}

pub(super) fn read_source(rev: &str, path: &str) -> SelectionResult<Vec<u8>> {
    command("git", ["show", &format!("{rev}:{path}")])
}
