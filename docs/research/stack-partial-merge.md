# What GitHub does to a stack when its bottom layer merges

Ticket: ilteoood/pr-watchdog#31 (parent map #26). Researched 2026-12-05.

## Short answer

- **The stack survives, with the same `number` and `id`.** It is not re-created and it does not shrink: merged layers stay in the stack, `size` keeps counting them and `position` keeps their original index. `open` stays `true` while any layer is open.
- **The next unmerged layer is retargeted onto the trunk automatically** and rebased by the server. Its `base.ref` becomes the stack's `base.ref` (for example `main`), a few seconds after the merge. Layers above it keep targeting the head branch of the layer below them.
- **A merged prefix is the only shape that exists.** Across 101 live stacks no merged layer sits above an unmerged one. Merging a mid-stack layer through the API is possible, but it always merges every open layer below it too; it is never isolated.
- **The watchdog must not use `position == 1` or "has a merged layer" to identify the bottom.** The bottom layer to act on is the lowest-`position` layer that is open. Its `position` is greater than 1 once something below it merged.
- **Not observed anywhere:** an open layer above a closed-unmerged layer, and the exact payload in the seconds between the merge and the retarget.

## Sources

| Id | Source |
| --- | --- |
| D1 | https://docs.github.com/en/pull-requests/how-tos/merge-and-close-pull-requests/merging-stacked-pull-requests |
| D2 | https://docs.github.com/en/pull-requests/reference/stacked-pull-requests |
| D3 | https://docs.github.com/en/rest/pulls/stacks (REST stacks endpoints, API version 2026-03-10) |
| D4 | https://docs.github.com/en/rest/pulls/pulls?apiVersion=2026-03-10 (`merge`, `merge-async`, `merge-async/{uuid}`, `Pull Request Stack` schema) |
| D5 | https://docs.github.com/en/pull-requests/reference/stacked-pull-requests-apis-and-webhooks |
| D6 | https://docs.github.com/en/pull-requests/reference/stacked-prs-cli-commands |
| D7 | https://github.com/github/gh-stack/blob/main/docs/src/content/docs/faq.md |
| D8 | https://github.blog/changelog/2026-10-06-stacked-pull-requests-generally-available/ |
| L | Live calls made with `gh api` (read-only `GET` only), listed under [Live evidence](#live-evidence) |

pr-watchdog itself has no stacks: `GET /repos/ilteoood/pr-watchdog/stacks` returns `200` with body `[]`, and its pull request payloads carry no `stack` key (L0). All live evidence therefore comes from public repositories that use stacks: `astral-sh/uv`, `github/gh-stack`, `cli/cli`. The sibling ticket's file (`research/live-stack-api`) did not exist on `origin` when this was written.

## 1. The stack object after the bottom layer merges

Claim: the stack keeps its number, is not re-created, and is not reduced to a one-layer stack.

- D7 ("Unstacking only removes open, draft, and closed PRs … Merged and queued PRs remain part of the stack"): merged layers stay in the stack; the stack persists.
- D3 `open` (via StackQL mirror of the schema, https://github-provider.stackql.io/services/pulls/stacks/): "Whether the stack has any open pull request. False when all pull requests are merged or closed."
- D1: once every layer is merged the stack is complete and cannot be extended; new branches on top get a new stack.
- L1, stack `22534` in `astral-sh/uv`: layers `[22466 merged, 22533 open]`.
  - `created_at` is `2026-10-14T11:00:56Z`, three and a half hours before layer 22466 merged (`merged_at` `2026-10-14T14:39:06Z`). Same stack, not re-created.
  - `open` is `true`, `pull_requests` still has two entries, and the merged layer is entry 1.
- L2, `GET /pulls/22533` (the remaining layer) reports `stack: {id: 2113454, number: 22534, position: 2, size: 2, base: {ref: "main", sha: ...}}`. `size` still counts the merged layer and `position` is still 2.
- L2, `GET /pulls/22466` (the merged layer) still carries the same `stack` object with `position: 1`.
- L3, ten live stacks have a merged prefix and open layers on top, for example `20589` with layers `MMOOOO` and `23426` with `MMMOOOOOOOOOO`. None collapses to its open layers.
- A stack whose layers are all merged or closed reports `open: false` and is still returned by `GET /stacks` and `GET /stacks/{n}` (L4: `23016` returns `{"number":23016,"open":false}`). `GET /stacks` is not limited to open stacks.

Consequence: a stack never "becomes a one-layer stack". A stack with one remaining open layer has `size >= 2`.

## 2. Retargeting of the upper layers

Claim: only the lowest unmerged layer is retargeted onto the trunk, automatically; layers above it keep their base.

- D1: "After the merge, the next unmerged pull request is automatically rebased to target the stack base directly, so it moves to the bottom".
- D7 ("Can I merge only part of a stack?"): "the lowest unmerged PR is updated to explicitly target the stack base (e.g., `main`). A cascading rebase is also automatically run to rebase the remaining unmerged branches."
- L5, `GET /repos/astral-sh/uv/issues/22533/timeline` shows the sequence for the layer above merged layer 22466:
  - `14:39:06Z` layer 22466 `merged` and `closed`;
  - `14:39:08Z` `automatic_base_change_succeeded` on 22533;
  - `14:39:09Z` `head_ref_deleted` on the merged layer 22466;
  - `14:39:12Z` `head_ref_force_pushed` on 22533 (the server rebase, six seconds after the merge).
  So the retarget is server-side, takes about two seconds, and is followed by a force-push of the layer's head branch, which changes its head `sha`.
- L2: the remaining layer's `base.sha` (`6fe4f0f5…`) differs from the base `sha` recorded on the merged layer (`5cc7f15c…`) because the trunk moved and the layer was rebased.
- L3, `GET /stacks/{n}` on the ten partially merged stacks: in every one the lowest open layer has `base.ref == stack.base.ref` (`main`), and layers above it keep the previous layer's head branch as base. Example, stack `23426`:

  | layer | state | `base.ref` |
  | --- | --- | --- |
  | 23419 | merged | `main` |
  | 23420 | merged | `konsti/publish-reserve-sigstore-audience` |
  | 23421 | merged | `konsti/sigstore-ephemeral-key` |
  | 23422 | open | `main` |
  | 23423 | open | `konsti/sigstore-fulcio-certificate` |
  | 23424 | open | `konsti/sigstore-dsse-envelope` |

- A merged layer keeps the base it had when it merged (23420 and 23421 above), so merged layers are not retargeted.
- A closed-unmerged layer is not reliably retargeted: L6 stack `23016` (`MC`) has closed layer `23015` still based on the merged layer's head branch `charlie/remove-inline-sources`, while L6 stack `21155` (`MMC`) has closed layer `21154` based on `main`.
- D8: when a stack's *base branch* is deleted, GitHub retargets the stack onto a new base instead of closing the bottom pull request. D6 ("Retargeted stacks"): the stack keeps its stack and pull request numbers but the branches are not rebased until `gh stack sync`/`rebase` runs. This is a different trigger from a bottom-layer merge and is not exercised by the watchdog.

## 3. Merging a mid-stack layer through the API

Claim: it is possible, but never in isolation; it merges every open layer below it, and the layers above stay open.

- D1: "You cannot merge a mid-stack pull request in isolation, the pull requests below it will always merge with it." "You can merge any number of pull requests at once, as long as they form a contiguous group starting from the lowest unmerged pull request."
- D4 `PUT /repos/{owner}/{repo}/pulls/{pull_number}/merge-async`: "This is the required API for merging stacked pull requests. For a stacked pull request, the operation includes all open downstack pull requests." Returns `202` with a UUID.
- D5 and D4 `PUT .../pulls/{n}/merge`: "This endpoint does not support stacked pull requests or merging with a merge queue." The ticket for the exact refusal body is #27 and was not repeated here.
- D5: "A stack merge request is atomic, meaning either the whole group of pull requests merges, or is added to the merge queue, or none of it is." D6 `gh stack merge`: "if any PR in that exact merge set cannot be merged, none are".
- D7: "PRs above the selected one remain open. After the merge, the lowest unmerged PR is updated to target the stack base directly".
- L3, shape of every stack seen: across all 101 `astral-sh/uv` stacks, 12 `github/gh-stack` and 14 `cli/cli` stacks, the per-layer state strings (`M` merged, `O` open, `C` closed unmerged, bottom first) always match `M*O*` or `M*C*` or `O*C*`. No merged layer was ever above an unmerged one. So merging a strict prefix is the only way a stack gets partially merged, which settles the mixed-trust ticket's question: a prefix can be merged, a non-prefix subset cannot.
- L3, evidence that a prefix of a larger stack is merged as one group: in stack `23426` layers 23419, 23420 and 23421 have `merged_at` `11:13:23Z`, `11:13:25Z`, `11:13:27Z` on `2026-12-04` while ten more layers stay open. In stack `21588` eight layers carry `merged_at` values one second apart (`18:37:23Z` … `18:37:30Z`). Contrast stack `22893`, whose two merged layers are 19 minutes apart (`22:02:05Z`, `22:21:26Z`): those were separate merges. Which pull request number was *requested* cannot be read from the API; only that the merged set is a prefix.
- Not exercised: I did not call `merge-async`. `astral-sh/uv` grants this token only `pull` (`GET /repos/astral-sh/uv` → `permissions: {push: false, ...}`), and probing a merge endpoint on someone else's pull request is outside the read-only rule.

## 4. Pull request payloads when the stack is incomplete or the base layer is gone

The `stack` object on a pull request (D4 schema `Pull Request Stack`; L2) has exactly these keys: `base {ref, sha}`, `id`, `number`, `position`, `size`. D4 lists an optional `draft` key; it was not present in any payload seen. It is absent (key missing, not `null`) when the pull request is not in a stack (L7, `GET /pulls?state=open`, 73 of 100 pull requests had no `stack` key, 27 had it).

Payload facts that matter after a partial merge, all L2/L3 unless noted:

- `stack.number`, `stack.id`, `stack.size` are identical on every layer of the stack, merged or not. `stack.base.sha` is the same on all layers of a stack in the payloads seen (L2: 22466 and 22533 both report `6fe4f0f5…`), even though the merged layer's own `base.sha` is the older `5cc7f15c…`.
- `stack.position` is the index in the original stack and includes merged layers. The lowest open layer of `22534` has `position: 2`; of `23426` has `position: 4`; of `21588` has `position: 9`. `position == 1` is **not** "bottom of the remaining stack".
- The lowest open layer has `base.ref == stack.base.ref`. A layer above it has `base.ref` equal to the head `ref` of the layer below.
- The merged layer's payload has `state: "closed"`, `merged: true`, `merged_at` set, `mergeable: null`, `mergeable_state: "unknown"` and still the `stack` object.
- A layer's own `mergeable`/`mergeable_state` is not stack-aware: the lowest open layer of `22534` reports `mergeable: false`, `mergeable_state: "dirty"` and a closed layer of `21155` reports the same, whereas the lowest layer of stack `23139` reports `mergeable: true`, `mergeable_state: "clean"` (L2, L6). The stack-level conditions in D1/D2 (all layers below approved, passing checks, linear history) are not exposed by these fields.
- List endpoint `GET /pulls?state=open&per_page=100` carries the same `stack` object (`id`, `number`, `base`, `size`, `position`), but `mergeable` is `null` as usual for list payloads (L7).
- The `stack` object is returned with the default API version `2022-11-28` and with `2026-03-10`; the same stack came back with no version header and with `X-GitHub-Api-Version: 2022-11-28` (L8). `src/github.rs:114` pins `2022-11-28`, so the watchdog does not need to change the header to read stacks. D4/D5 say merging stacked pull requests needs the `merge-async` endpoint, which is documented under `2026-03-10`; whether it also answers under `2022-11-28` was not tested.
- `GET /repos/{owner}/{repo}/stacks` (D3, L3): `pull_requests[]` carries `number`, `state`, `draft`, `merged_at`, `head {ref, sha}` only. It has no `base`. To see each layer's `base.ref` use `GET /stacks/{stack_number}` (D3, L1) or the pull request itself.
- `GET /stacks?pull_request={n}` returns the stack containing `n` for both a merged layer and an open layer (`[{"number":22534,"open":true}]` for 22466 and 22533) and `[]` for a pull request that is not in a stack (L9). `GET /stacks/22533`, a pull request number, returns `404 {"message":"Not Found", ...}` — a stack number is not a pull request number (L9; D6 says stack and pull request numbers never overlap).
- Closed layers inside a stack keep the `stack` object: stack `23139` has an open bottom layer and a closed top layer, both with `size: 2` and positions 1 and 2 (L6).

Not observed: a closed-unmerged layer *below* an open layer (no stack in the 127 sampled contained a `C` followed by `O` or `M`), so what GitHub does to the layers above a bottom layer that is closed without merging is not recorded here. D7 only says unstacking removes "open, draft, and closed" pull requests.

## 5. Races the watchdog can hit

All are inferences from the documented contract plus the live timestamps in L5; none was reproduced.

1. **Retarget window.** After the bottom layer merges, the next layer's `base.ref` is still the merged layer's head branch for about two seconds (L5: `merged` `14:39:06Z`, `automatic_base_change_succeeded` `14:39:08Z`) and the branch is force-pushed at about six seconds (`14:39:12Z`). A pass in that window sees a stack whose lowest open layer is not based on the trunk and whose head `sha` is about to change. The state is not observable from a snapshot afterwards, so it was not captured.
2. **Merge request refers to a stale view.** `merge-async` merges "all open downstack pull requests" at execution time, not the set listed earlier (D4). If a human merges the bottom layer between the watchdog's list and its request, a request for layer N now covers one layer fewer. If a layer below is pushed to, closed or removed, the set changes without the watchdog knowing.
3. **Head sha guard.** The `sha` body parameter is "SHA that pull request head must match to allow merge. If not provided, the current head of the PR at the time of the request will be used; if the PR is pushed in between the merge being requested and being executed, the merge will be cancelled" (D4). Sending the listed head `sha` turns a push after listing into a cancellation, but only for the requested pull request's head, not for layers below it.
4. **Late failure.** `merge-async` only checks basic state (open, not draft) synchronously; branch protection and repository rules are evaluated later and surface as `status: "failed"` on `GET .../merge-async/{uuid}` (D4, D5). Results are kept 24 hours, then `404` (D4). A `202` therefore does not mean the stack merged, and a result of `enqueued` is final for the merge-queue path without meaning merged (D4).
5. **Concurrent request.** A second `merge-async` for the same pull request while one is pending returns `409` with the pending request's UUID and options (D4). `POST /stacks/{n}/add` and `/unstack` return `409` "when the stack is being modified by another request" (D3), so stack membership itself can change under the watchdog if a human restructures the stack.
6. **Merge-queue repositories.** With a queue, the whole stack is enqueued as one group and, if one pull request is ejected, every pull request above it is ejected too (D1, D2). A layer can be `enqueued` but not yet `merged` and cannot be unstacked (D3, D7).
7. **Linear history.** Merging requires a fully linear stack; a push to a lower branch or a moved trunk makes it non-linear until the stack is rebased (D1, D2). After a partial merge the server rebases the remainder (L5), but a pass during that rebase may see a non-linear stack.

## What the watchdog can still act on

Derived from sections 1–4; these are conclusions, not additional evidence.

- A stack with merged layers and open layers above is still one stack with the same number. Re-fetch it by `GET /stacks/{number}` (or `?pull_request=n`) every pass rather than caching layers.
- The actionable layers are the open ones; the lowest open layer is the one that is now directly on the trunk. Judge the stack as the set of its open layers, and read `position`/`size` only as an index.
- Treat a pass that finds the lowest open layer with `base.ref != stack.base.ref` as "settling" and skip it, instead of treating it as an incomplete stack.

## Live evidence

All calls are `GET`, authenticated as the machine's `gh` user, run on 2026-12-05. `JQ` filters are the ones used for the counts.

| Id | Request |
| --- | --- |
| L0 | `GET /repos/ilteoood/pr-watchdog/stacks` → `200 []`; `GET /repos/ilteoood/pr-watchdog/pulls/25` → keys contain no `stack` |
| L1 | `GET /repos/astral-sh/uv/stacks/22534` with `X-GitHub-Api-Version: 2026-03-10` |
| L2 | `GET /repos/astral-sh/uv/pulls/22466`, `.../pulls/22533`, `.../pulls/23422`, `.../pulls/23130` |
| L3 | `GET /repos/astral-sh/uv/stacks?per_page=100` (`--paginate`, 101 stacks), then `GET /repos/astral-sh/uv/stacks/{n}` for the ten stacks with merged and open layers: `23426`, `22893`, `22534`, `22386`, `22058`, `21718`, `21649`, `21588`, `21550`, `20589`; plus `GET /repos/github/gh-stack/stacks?per_page=100` (12) and `GET /repos/cli/cli/stacks?per_page=100` (14) |
| L4 | `GET /repos/astral-sh/uv/stacks/23016` |
| L5 | `GET /repos/astral-sh/uv/issues/22533/timeline` and `.../issues/22466/timeline` |
| L6 | `GET /repos/astral-sh/uv/stacks/{23139,23016,21155}` and the pull requests in each |
| L7 | `GET /repos/astral-sh/uv/pulls?state=open&per_page=100` |
| L8 | `GET /repos/astral-sh/uv/pulls/22533` and `GET .../stacks?pull_request=22533` with no version header and with `X-GitHub-Api-Version: 2022-11-28` |
| L9 | `GET /repos/astral-sh/uv/stacks?pull_request={22466,22533,23572}`; `GET /repos/astral-sh/uv/stacks/22533` → `404` |

State string used in L3 (`M` merged, `O` open, `C` closed unmerged, bottom first):

```sh
jq -r '.[] | [.pull_requests[] | (if .merged_at != null then "M" elif .state == "open" then "O" else "C" end)] | join("")'
```
