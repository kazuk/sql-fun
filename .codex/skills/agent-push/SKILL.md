---
name: agent-push
description: Review outgoing Git changes and publish authorized refs from an agent session. Use before every push and before submitting a PR even if no push is needed.
---

# Agent push

Confirm the publication and its scope are authorized. This skill grants no
permission to publish, delete refs, or rewrite history.

## Identify outgoing changes

From the repository root, run the attached script with an operation, source
(HEAD or a local branch name), configured remote and destination branch name.
Use short branch names. Each invocation targets one branch. For example:

```bash
.codex/skills/agent-push/scripts/push preview HEAD origin topic --set-upstream
```

Preview runs Git in dry-run porcelain mode. Check the mapping and every URL
from `git remote get-url --push --all origin` for the selected remote. Confirm
that each endpoint is authorized. Resolve SOURCE with `git rev-parse HEAD` or
`git rev-parse refs/heads/NAME` for a named source. Clarify ambiguous bases
or destinations before proceeding.

Use `--set-upstream` when tracking is requested. For an authorized rewrite,
supply `--force-with-lease=OLD` with the full reviewed destination commit ID
in both operations. The lease applies only to the destination branch.

- For an existing branch, fetch the destination ref from the actual push URL
  and record its current tip as OLD. Review `git log OLD..SOURCE` and
  `git diff OLD SOURCE` with the resolved commits. For a rewrite, also inspect
  `git log SOURCE..OLD` for commits that would disappear.
- For a new branch, refresh the integration base specified by the task or PR.
  Use `git merge-base BASE SOURCE` as OLD in the same log and diff commands.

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

After review, repeat the same inputs with the `publish` operation:

```bash
.codex/skills/agent-push/scripts/push publish HEAD origin topic --set-upstream
```

If Git rejects the push, inspect the reason and refresh the review before
retrying. Do not escalate to a force push without authorization.
