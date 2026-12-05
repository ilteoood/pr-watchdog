# Rebasing a native stack without a clone

Ticket: ilteoood/pr-watchdog#30. Researched 2026-12-05.

## Short answer

1. **There is no endpoint behind the "Rebase stack" button.** The REST Stacks API has five operations (list, create, get, add, unstack) and no rebase. GraphQL has no stack mutation at all. A live probe confirms the route does not exist (see [Live probes](#live-probes)).
2. **No single call reaches the same result.** The button does a server-side cascade: rebase onto the trunk, then each branch onto the one below, bottom to top, force-pushing each. The closest per-branch building blocks are `PUT .../pulls/{n}/update-branch` (REST, merge only) and the GraphQL `updatePullRequestBranch` mutation, which is the only API that can rebase (`updateMethod: REBASE`).
3. **Retargeting with `base` is not part of the sequence.** Layer bases already point at the branch below, and GitHub itself retargets the lowest layer after a merge. Per the GitHub CLI's own source, the Stacks API owns the base relationships.
4. **The safe fallback is a bottom-up merge update**, one layer at a time, waiting for each asynchronous update to land before touching the next layer. A bottom-up *rebase* update is not equivalent to the cascade and should not be used (see [Why not rebase](#why-not-a-bottom-up-rebase)).
5. **History-preserving:** merge-based `update-branch` (it can still dismiss approvals, see the destructive table). **History-rewriting:** any rebase (force push). **Changes what the reviewer sees:** any base change.

## What the "Rebase stack" button does

- Shown in the merge box when the stack is not linear, for example after changes were pushed to a lower branch or after the trunk moved ahead. [GitHub docs, managing stacked PRs, L72-L83](https://github.com/github/docs/blob/65078419f0c9041fbb2540a2d561b490af7d558c/content/pull-requests/how-tos/create-pull-requests/managing-stacked-pull-requests.md#L72-L83); [stacked PR reference, L61-L65](https://github.com/github/docs/blob/65078419f0c9041fbb2540a2d561b490af7d558c/content/pull-requests/reference/stacked-pull-requests.md#L61-L65)
- Server-side cascade, in this order (same source, L74-L78):
  1. rebase the entire stack on the latest trunk;
  2. rebase every unmerged branch on its base branch, bottom to top;
  3. force-push each rebased branch.
- Afterwards every PR reflects the new branches and CI is re-triggered (same source, L80).
- The commits are signed and approvals survive when the diff is unchanged, even with "dismiss stale approvals" enabled. [Merging stacked PRs, L25](https://github.com/github/docs/blob/65078419f0c9041fbb2540a2d561b490af7d558c/content/pull-requests/how-tos/merge-and-close-pull-requests/merging-stacked-pull-requests.md#L25), [stacked PR reference, L63-L65](https://github.com/github/docs/blob/65078419f0c9041fbb2540a2d561b490af7d558c/content/pull-requests/reference/stacked-pull-requests.md#L63-L65). The docs contradict themselves on signing: the managing page says server-side rebase commits are **not** signed (L70, L83). Treat signing as unresolved.
- Squash-merged lower layers are handled with `git rebase --onto <squash commit> <old tip of merged branch>`, which a per-branch rebase cannot reproduce without knowing the old tip. [gh-stack FAQ](https://github.com/github/gh-stack/blob/80b6d6e910cc1b7eaa26b961d7721ade21084fed/docs/src/content/docs/faq.md) ("How does squash merge work?").
- After merging the bottom PR, GitHub already retargets the next PR to the stack base and runs the cascading rebase itself. [Merging stacked PRs, L45](https://github.com/github/docs/blob/65078419f0c9041fbb2540a2d561b490af7d558c/content/pull-requests/how-tos/merge-and-close-pull-requests/merging-stacked-pull-requests.md#L45); gh-stack FAQ "Can I merge only part of a stack?".

## Is there an endpoint? No.

| Surface | Evidence |
| --- | --- |
| REST Stacks API | OpenAPI description 1.1.4 (`api.github.com.2026-03-10.json`) lists exactly: `GET/POST /repos/{owner}/{repo}/stacks`, `GET /stacks/{stack_number}`, `POST /stacks/{stack_number}/add`, `POST /stacks/{stack_number}/unstack`. [rest-api-description@b92256c](https://github.com/github/rest-api-description/blob/b92256ce46b5b43d8b43e016c9a8158167a23b0a/descriptions-next/api.github.com/api.github.com.2026-03-10.json) |
| GraphQL | "The GraphQL API is read-only for stacks; there are no stack mutations." [APIs and webhooks, L46](https://github.com/github/docs/blob/65078419f0c9041fbb2540a2d561b490af7d558c/content/pull-requests/reference/stacked-pull-requests-apis-and-webhooks.md#L46). Live introspection of `Mutation` (2026-12-05) returned no field matching `rebase` or `stack`. |
| Merge | `PUT /pulls/{n}/merge-async` is the only stack-aware write besides the Stacks API, and it merges. |
| CLI | `gh stack rebase` is local git. The GitHub CLI extension's client interface has no rebase call: it only has `UpdatePRBase`, `CreateStack`, `AddToStack`, `Unstack`, `MergeStackAsync`. [gh-stack@80b6d6e `internal/github/client_interface.go`](https://github.com/github/gh-stack/blob/80b6d6e910cc1b7eaa26b961d7721ade21084fed/internal/github/client_interface.go) |

Webhooks and the `stack` object on PR resources are read-only. [APIs and webhooks, L16-L27, L48-L52](https://github.com/github/docs/blob/65078419f0c9041fbb2540a2d561b490af7d558c/content/pull-requests/reference/stacked-pull-requests-apis-and-webhooks.md#L16-L27)

I could not inspect the web UI's own request (it is not a documented API); the button may use an internal endpoint, but nothing public exposes it.

## The sequence a caller can use instead

### Reading the stack (read-only)

- `GET /repos/{owner}/{repo}/stacks/{stack_number}` returns `pull_requests` ordered bottom to top, each with `number`, `state`, `draft`, `merged_at`, `head.ref/sha`, `base.ref/sha`. A pull request's own REST resource carries `stack.{id,number,base,size,position}`. Schemas `pull-request-stack`, `pull-request-stack-pull-request` in the OpenAPI description above. GraphQL equivalent: `PullRequest.stack { baseRefName number size entries }` and `stackEntry { position }`.
- For each open layer compute "does it contain the tip of the layer below": `GET /repos/{owner}/{repo}/compare/{below_head_sha}...{layer_head_sha}` and read `behind_by` (layer 1 compares against the stack base ref). `behind_by == 0` means the layer is already up to date. The `commit-comparison` schema defines `ahead_by`, `behind_by`, `status` (`diverged`, `ahead`, `behind`, `identical`).
- GraphQL also offers `viewerCanUpdateBranch`: "Whether or not the viewer can update the head ref of this PR, by merging or rebasing the base ref. If the head ref is up to date or unable to be updated by this user, this will return false." Use it as a combined "needs update and I may do it" check. [octokit/graphql-schema@a1bab6a `schema.graphql`](https://github.com/octokit/graphql-schema/blob/a1bab6af3293ad7109398909ac4e5492d97fcf55/schema.graphql), confirmed by live introspection of `PullRequest` fields (`canBeRebased`, `mergeStateStatus`, `viewerCanUpdateBranch` exist).

### Fallback: merge-based update, bottom to top

For layer 1 .. N (open, non-draft handling is a policy choice, not an API constraint):

1. Skip the layer if `behind_by == 0` (or `viewerCanUpdateBranch` is false).
2. `PUT /repos/{owner}/{repo}/pulls/{n}/update-branch` with `{"expected_head_sha": "<current head sha>"}`. It "updates the pull request branch with the latest upstream changes by merging HEAD from the base branch into the pull request branch." Returns `202 {"message":"Updating pull request branch.","url":...}`; errors listed in the description are `403` and `422`. `expected_head_sha` mismatch gives `422`. [OpenAPI `pulls/update-branch`](https://github.com/github/rest-api-description/blob/b92256ce46b5b43d8b43e016c9a8158167a23b0a/descriptions-next/api.github.com/api.github.com.2026-03-10.json)
3. `202` only means accepted. Poll the PR (or the branch ref) until `head.sha` changes before updating the next layer, because layer N+1's base is layer N's head.
4. Stop at the first failure and leave the layers above untouched.

Why this works without a clone: layer N+1 already contains the old tip of layer N. A merge update adds a commit on top of layer N instead of rewriting it, so the old tip stays an ancestor of the new one, and updating layer N+1 is a clean merge of the new layer N tip.

Open point, not verified: whether a stack made of merge-updated layers counts as "fully linear history between its branches" for the merge box. The docs define it only as a requirement (stacked PR reference, L74, L99-L103) and gh-stack describes the rebase result as "each branch has the tip of the previous layer in its commit history" ([CLI reference, `gh stack rebase`](https://github.com/github/docs/blob/65078419f0c9041fbb2540a2d561b490af7d558c/content/pull-requests/reference/stacked-prs-cli-commands.md#L418)), which merge updates also satisfy. I did not perform an update, so I cannot confirm the merge box accepts it. Sibling ticket #27 or a throwaway repository should confirm.

### Why not a bottom-up rebase

GraphQL `updatePullRequestBranch(input: {pullRequestId, expectedHeadOid, updateMethod: REBASE})` exists; `PullRequestBranchUpdateMethod` has `MERGE` (default) and `REBASE`. The REST endpoint has no `update_method` parameter in the OpenAPI description. [graphql-schema `UpdatePullRequestBranchInput`](https://github.com/octokit/graphql-schema/blob/a1bab6af3293ad7109398909ac4e5492d97fcf55/schema.graphql#L68174-L68194), live introspection of `PullRequestBranchUpdateMethod` returned `MERGE`, `REBASE`.

It is not a drop-in for the cascade. Rebasing layer 1 rewrites its commits. Rebasing layer 2 onto the *new* layer 1 then has to drop layer 2's copies of the *old* layer 1 commits. The documented server cascade and `gh stack` both handle this with `--onto` and a recorded old tip; a plain "update with rebase" only knows the current base and head. Whether GitHub's implementation drops the duplicates (git's patch-id detection) or raises spurious conflicts is not documented, and I could not test it without mutating a pull request. Treat it as unsafe until verified.

### Retargeting with `base`: not needed, probably not allowed

- `PATCH /pulls/{n}` accepts `base` ("The name of the branch you want your changes pulled into"). OpenAPI `pulls/update`.
- Layers are created with `base` equal to the head of the layer below and the Stacks API requires that: "Each pull request's base ref must match the previous pull request's head ref" (`POST /stacks`, `POST /stacks/{n}/add`). Nothing needs retargeting while the stack is intact.
- The GitHub CLI source states the opposite of what the sequence would need: `// Stack API owns base relationships — can't update directly.` followed by a warning and no `UpdatePRBase` call when the PR is already in a stack. [gh-stack@80b6d6e `cmd/submit.go` L461-L466](https://github.com/github/gh-stack/blob/80b6d6e910cc1b7eaa26b961d7721ade21084fed/cmd/submit.go#L461-L466). That is a code comment, not an API contract; the actual response of `PATCH base` on a stacked PR is unverified.
- When a lower layer merges or the stack base branch is deleted, GitHub moves the stack itself ([merging, L45](https://github.com/github/docs/blob/65078419f0c9041fbb2540a2d561b490af7d558c/content/pull-requests/how-tos/merge-and-close-pull-requests/merging-stacked-pull-requests.md#L45); [CLI reference, retargeted stacks, L380](https://github.com/github/docs/blob/65078419f0c9041fbb2540a2d561b490af7d558c/content/pull-requests/reference/stacked-prs-cli-commands.md#L380) says it "moves the stack onto a new base but does not rebase its branches", so that case still needs a rebase).

## Failure modes

| Case | What is documented | What the watchdog should do |
| --- | --- | --- |
| Conflict in a layer | Web docs: update-branch is only offered "when there are no merge conflicts and the branch is behind the base branch" ([keeping your PR in sync](https://github.com/github/docs/blob/65078419f0c9041fbb2540a2d561b490af7d558c/content/pull-requests/how-tos/create-pull-requests/keeping-your-pull-request-in-sync-with-the-base-branch.md)). The REST description lists only `403`/`422` for update-branch and does not document the conflict body. The CLI restores every branch when a sync hits a conflict ([CLI reference, L370](https://github.com/github/docs/blob/65078419f0c9041fbb2540a2d561b490af7d558c/content/pull-requests/reference/stacked-prs-cli-commands.md#L370)); a caller using per-layer updates has nothing to roll back to for layers already updated. | Stop at the conflicting layer, leave lower layers updated (a merge update is additive and harmless), do not touch layers above, report. Merge-based updates mean "all or nothing" cannot be guaranteed. |
| Non-linear stack (layer N+1's base is not layer N's head, a layer closed or missing, forks of the same base) | The Stacks API only accepts a strictly ordered list of PRs where each base equals the previous head. Closing a middle PR blocks every PR above it ([troubleshooting](https://github.com/github/docs/blob/65078419f0c9041fbb2540a2d561b490af7d558c/content/pull-requests/how-tos/merge-and-close-pull-requests/troubleshooting-stacked-pull-requests.md), "You closed a pull request in the middle of the stack"). `GET /stacks/{n}` returns a single ordered list, so a branching tree cannot be a native stack. | Treat any layer that is closed, or whose `base.ref` is not the previous layer's `head.ref`, as "cannot rebase the whole stack": do nothing. |
| Protected branch | "You may not be able to use the Update branch button if the HEAD branch of your pull request is a protected branch" (keeping-in-sync doc). A rebase rewrites the branch and needs force-push permission, which protected branches block by default ([protected branches, "Allow force pushes"](https://github.com/github/docs/blob/65078419f0c9041fbb2540a2d561b490af7d558c/content/repositories/configuring-branches-and-merges-in-your-repository/managing-protected-branches/about-protected-branches.md#L178-L187)). Required linear history forbids pushing merge commits, so a merge update fails on a layer branch covered by such a rule ([same page, L131-L135](https://github.com/github/docs/blob/65078419f0c9041fbb2540a2d561b490af7d558c/content/repositories/configuring-branches-and-merges-in-your-repository/managing-protected-branches/about-protected-branches.md#L131-L135)). A GitHub App needs write access to the head repository's contents (update-branch description). Cross-fork stacks are unsupported. | Expect `403`/`422`; stop and report. Check `viewerCanUpdateBranch` before calling. |
| Layer already up to date | GraphQL `viewerCanUpdateBranch` is `false` when "the head ref is up to date". The REST description does not say what update-branch returns for an up-to-date branch. | Skip with the `behind_by == 0` check; do not rely on the endpoint's response. |
| Concurrent push to the layer | `expected_head_sha` mismatch returns `422`. | Always send `expected_head_sha`; on `422`, re-read and stop. |
| Partial failure mid-cascade | The server cascade is described as one operation; per-layer calls are not atomic. | Order bottom to top so a stop always leaves a valid prefix. |

## Which operations are destructive, and what they do to a PR being reviewed

| Operation | Rewrites history? | Effect on a human reviewing |
| --- | --- | --- |
| `GET` stack / compare / PR | No | None. |
| `PUT .../update-branch` (merge) | No, adds a merge commit to the layer's head branch | Re-triggers CI. If the rule "dismiss stale pull request approvals" is on and the diff changes, approvals are dismissed: the docs name "clicks **Update branch**" explicitly ([protected branches, L81](https://github.com/github/docs/blob/65078419f0c9041fbb2540a2d561b490af7d558c/content/repositories/configuring-branches-and-merges-in-your-repository/managing-protected-branches/about-protected-branches.md#L81)). The pull request is "Updated" mid-review, so reviewers see new commits. Not destructive otherwise, and reversible only by pushing. |
| GraphQL `updatePullRequestBranch` with `REBASE` | Yes. Rebasing replaces the branch's commits, which requires a force-push (inference from "Force-pushes each rebased branch", the server-side rebase description; the mutation's own effect is documented only as "Update branch via rebase") | Commit SHAs change. Anyone with the branch checked out diverges. Commit-anchored review comments can become outdated; the docs warn this for base changes ("Review comments may also become outdated", [changing the base branch](https://github.com/github/docs/blob/65078419f0c9041fbb2540a2d561b490af7d558c/content/pull-requests/how-tos/create-pull-requests/changing-the-base-branch-of-a-pull-request.md)) and I found no equivalent statement for rebase. Approvals are dismissed under the same rule as above, unlike the native "Rebase stack" which keeps them when the diff is unchanged. |
| `PATCH /pulls/{n}` with `base` | No history change, but changes the diff the reviewer sees | The docs warn: "some commits may be removed from the timeline. Review comments may also become outdated" ([changing the base branch](https://github.com/github/docs/blob/65078419f0c9041fbb2540a2d561b490af7d558c/content/pull-requests/how-tos/create-pull-requests/changing-the-base-branch-of-a-pull-request.md)). A stacked PR's base is managed by the Stacks API, so avoid. |
| `POST /stacks/{n}/unstack` | No | Removes open, draft and closed PRs from the stack. The PRs keep their current base but lose the stack map and stack-wide merge requirements ([gh-stack UI guide, "Unstacking"](https://github.com/github/gh-stack/blob/80b6d6e910cc1b7eaa26b961d7721ade21084fed/docs/src/content/docs/guides/ui.md)). Never part of a rebase. |
| `PUT /pulls/{n}/merge-async` | Not a rebase | Merges the layer and everything below it. Out of scope here. |

Native "Rebase stack" for comparison: force-pushes every layer, but keeps approvals when the diff is unchanged. No caller can obtain that behaviour through the public API.

## Live probes

All with `gh api` against `ilteoood/pr-watchdog` on 2026-12-05, read-only or against a route/PR number that cannot exist:

| Request | Result |
| --- | --- |
| `GET /repos/ilteoood/pr-watchdog/stacks` | `200 []`: the Stacks API is enabled for this repository and there are no stacks. |
| `POST /repos/ilteoood/pr-watchdog/stacks/999999/rebase` | `404 {"message":"Not Found","documentation_url":"https://docs.github.com/rest","status":"404"}`. The generic documentation URL means the route does not exist. |
| `POST /repos/ilteoood/pr-watchdog/stacks/999999/unstack` | `404 {"message":"Not Found","documentation_url":"https://docs.github.com/rest/pulls/stacks#remove-pull-requests-from-a-pull-request-stack",...}`. The route-specific URL means the route exists and only the stack is missing. The contrast with `/rebase` is the evidence for "no endpoint". |
| `GET /repos/ilteoood/pr-watchdog/stacks/999999` | `404`, `documentation_url` `.../rest/pulls/stacks#get-a-pull-request-stack`. |
| `PUT /repos/ilteoood/pr-watchdog/pulls/999999/update-branch` with `update_method=rebase` | `404 Not Found`. Cannot reveal whether REST ignores or rejects `update_method`; unverified. |
| GraphQL `__type(name:"Mutation")` | No field matching `rebase` or `stack`; `updatePullRequestBranch`, `updateRef`, `updateRefs` present. |
| GraphQL `__type(name:"PullRequestBranchUpdateMethod")` | `MERGE`, `REBASE`. |
| GraphQL `__type(name:"PullRequestStack")` | Fields `baseRefName`, `entries`, `id`, `number`, `size`: read-only. |

No pull request was created, updated, merged, closed, or commented on.

## Not verified

- What `PUT update-branch` returns for an up-to-date branch or a conflict (no throwaway repository, no mutation allowed).
- Whether `update_method` on the REST endpoint is ignored or rejected.
- Whether a merge-updated stack satisfies the "fully linear history" merge requirement, and whether GraphQL `REBASE` on a stacked layer behaves like the server cascade.
- Behaviour of `PATCH base` on a stacked PR.
- Whether commits created by the server cascade are signed (the docs disagree).
- The pre-existing `update_branch` in `src/github.rs` was not changed; it issues the REST merge update only.
