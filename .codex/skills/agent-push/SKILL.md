---
name: agent-push
description: Review outgoing Git changes and publish authorized refs from an agent session. Use before every push and before submitting a PR even if no push is needed.
---

# Agent push

Confirm the publication and its scope are authorized. This skill grants no
permission to publish, delete refs, or rewrite history.

## Identify outgoing changes

Replace only the executable name in the intended Git command. Keep all global
options in order. Insert `--dry-run --porcelain` immediately after `push` to
preview the mappings without publishing. For example:

```bash
agent-push -C repo push --dry-run --porcelain -u origin HEAD:refs/heads/topic
```

Check each push URL and source-to-destination mapping against the intended
publication, including configured defaults, renamed branches and extra refs.
Use the same repository and global options for inspection. Resolve each source
with `git rev-parse` even when it differs from HEAD. Clarify ambiguous destinations
or bases before proceeding.

- For an existing branch, fetch the destination ref from the actual push URL
  and record its current tip as OLD. Review `git log OLD..SOURCE` and
  `git diff OLD SOURCE` with the resolved commits. For a rewrite, also inspect
  `git log SOURCE..OLD` for commits that would disappear.
- For a new branch, refresh the integration base specified by the task or PR.
  Use `git merge-base BASE SOURCE` as OLD in the same log and diff commands.
- Check deletions and tag changes individually against the intended effect.

Review the committed changes and changed paths for each mapping. Uncommitted
edits are excluded. Repeat affected comparisons if the source or destination
changes before publication.

## Before PR submission

Complete this review for the PR diff even if the branch is already published.
Review materially enlarged functions. If a function combines distinct
responsibilities or is difficult to follow, split it into cohesive helpers.
Include surrounding control flow where needed, preserve behavior and avoid
unrelated cleanup.

Run `.local/bin/check-test-flow` without `--step` before submitting the PR.
Targeted steps supplement this run during development. Routine pushes do not
by themselves require a full run.

## Publish

For an authorized push, run the reviewed command without the preview flags:

```bash
agent-push -C repo push -u origin HEAD:refs/heads/topic
```

If Git rejects the push, inspect the reason and refresh the review before
retrying. Do not escalate to a force push without authorization.
