---
name: agent-push
description: Review outgoing Git changes and publish the task’s branch from an agent session. Use before every push and before submitting a PR even if no push is needed.
---

# Agent push

Publish only to the remote and branch in scope for the task.

## Identify outgoing changes

Identify the actual PR target or the integration base specified by the task.
For any branch intended for a PR covered by `.github/workflows/build-test.yml`,
use `strict` from the first push onward. The `pr-freshness` job requires the
latest base tip to be an ancestor of the PR head, even when GitHub branch
protection allows an older base.

Use `relaxed` only when neither CI nor branch rules require the latest base
tip. Use `strict` if either requires it. Stop if the target or policy is unclear.
Check that every endpoint from `git remote get-url --push --all origin`
is in scope for the task.

From the repository root, supply the operation, source (HEAD or a local branch),
destination remote and branch, base remote and branch, and policy. Use short
branch names. This example assumes a strict policy on origin/main.

```bash
.codex/skills/agent-push/scripts/push preview HEAD origin topic \
    origin main strict --set-upstream
```

On first and subsequent pushes the script refreshes the base before checking
for conflicts and applying the ancestry policy. A newer base alone does not
require a rebase under a relaxed policy. Report failures and stop the review.

For a normal push, omit the lease. Use `--set-upstream` when tracking is
requested.

When a PR update requires a rebase, the caller records and reviews the
current destination tip if the branch exists, rebases, resolves conflicts
and verifies the result.
Then restart preview. For a rewrite, use `--force-with-lease=OLD` in both
preview and publish, replacing OLD with the full commit ID of the reviewed
destination tip.

Review each mapping in the dry run. The script reports the destination tip
as OLD, or the merge base for a new branch. Use the reported commit IDs for
`git log OLD..SOURCE` and `git diff OLD SOURCE`. For a rewrite, also inspect
`git log SOURCE..OLD` for commits that would disappear.

## Review Markdown

When preview reports `Markdown=no`, skip this section. Otherwise load
[Humanizer](https://github.com/blader/humanizer/blob/772ddef05eaca885ea74a24eb3ff56c96a200a3b/SKILL.md)
and use the active agent to review added or modified English prose in the
committed diffs. Preserve technical meaning, identifiers, examples and unrelated
text. Deletions and pure renames may have no new prose. Report only actionable
findings with the location, reader impact and suggested correction.

Stop on findings or incomplete checks. Never edit files, stage changes, commit
or rewrite history during this skill. The caller makes corrections and invokes
the skill again on the completed revision.

## Before PR submission

Complete this review for the PR diff even if the branch is already published.
Review materially enlarged functions. If a function combines distinct
responsibilities or is difficult to follow, split it into cohesive helpers.
Include surrounding control flow where needed, preserve behavior and avoid
unrelated cleanup.

Run `.local/bin/check-test-flow` without `--step` before submitting the PR.
Targeted steps supplement this run during development. Before each push,
run the applicable checks on the completed revision. Stop if verification
leaves changes for the caller to review.

## Publish

Repeat the preview inputs with the review ID after successful review. For
Markdown, also attest to a successful Humanizer review with that ID. The
example assumes Markdown changes and a successful full run on SOURCE.

```bash
.codex/skills/agent-push/scripts/push publish HEAD origin topic \
    origin main strict --set-upstream \
    --reviewed="$ID" --humanized="$ID" --verified="$SOURCE"
```

Supply `--verified` only for a completed, successful full run on the exact
outgoing revision. These inputs record the agent’s review and verification.
For Markdown changes, the script requires a clean checkout of SOURCE even
when reusing a full run. Without a matching run, it runs `markdown-lint`
including Vale and checks the checkout again. Report failures and stop.
Repeat preview and review if the comparison changes. If Git rejects the push,
investigate remote changes before retrying. Never refresh a rejected lease
without reviewing the new tip.
