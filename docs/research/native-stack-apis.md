# Native stack APIs: what GitHub exposes

Ticket: ilteoood/pr-watchdog#28. Probed live on 2026-12-05 with `gh api` (classic token, scopes `gist, read:org, repo, workflow`), read-only `GET` calls only (plus three unauthenticated `POST`s that GitHub refused with 401, and one mistaken authenticated `POST /user/repos` with no name, refused with 422; nothing was created or changed).

Live probes ran mainly against `vercel/next.js` (455 stacks, 127 open) and `github/gh-stack` (12 stacks, all closed). Every `GET repos/OWNER/REPO/...` line below is such a call.

## Sources

| Short name | Source |
| --- | --- |
| OpenAPI | `github/rest-api-description`, commit `b92256ce46b5b43d8b43e016c9a8158167a23b0a`, `descriptions/api.github.com/api.github.com.2022-11-28.json` and `...2026-03-10.json` (the stack schemas and the four stack paths are identical in both) |
| REST docs | https://docs.github.com/en/rest/pulls/stacks |
| APIs and webhooks reference | https://docs.github.com/en/pull-requests/reference/stacked-pull-requests-apis-and-webhooks (source: `github/docs`, `content/pull-requests/reference/stacked-pull-requests-apis-and-webhooks.md`) |
| Stack rules | https://docs.github.com/en/pull-requests/reference/stacked-pull-requests (source: `content/pull-requests/reference/stacked-pull-requests.md`, `data/reusables/pull_requests/pr-stack-definition.md`, `data/features/pr-stacks.yml`) |
| Webhook docs | https://docs.github.com/en/webhooks/webhook-events-and-payloads?actionType=stacked#pull_request |
| GraphQL | live introspection of `https://api.github.com/graphql` (`__type`) |
| gh-stack | GitHub's own client, `github/gh-stack`, `internal/github/github.go` |

## Short answer

- A stack is an ordered chain of pull requests in one repository, each targeting the branch of the one below, landing on one trunk branch (APIs and webhooks reference; Stack rules).
- Every pull request returned by `GET /pulls` (list) and `GET /pulls/{n}` carries a `stack` object when it is in a stack, with the key absent otherwise: `{id, number, base:{ref,sha}, size, position}`. That tells a pass which PRs are stacked and which stack they belong to for free, with no extra call.
- The ordered layers come from `GET /stacks/{stack_number}`: `pull_requests` is ordered bottom to top (position 1 is nearest the trunk). One call per stack. `GET /stacks` returns the same ordering, in pages of up to 100 stacks, newest stack number first, with no state filter; `?pull_request=N` returns the single stack containing a PR.
- Layer entries carry state, draft, `merged_at`, head and (detail only) base refs, but not `mergeable`, `mergeable_state`, reviews or checks. Those still need `GET /pulls/{n}` per layer.
- Merged and closed layers stay in the stack.
- Reads need only "Pull requests: read" (or classic `repo`/`public_repo`), which the watchdog's documented token already has. Both stack endpoints work with the `X-GitHub-Api-Version: 2022-11-28` header the watchdog already sends.

## 1. The `stack` object on a pull request

Appears on: `GET /repos/{o}/{r}/pulls/{n}`, `GET /repos/{o}/{r}/pulls` (list), `POST /pulls`, `PATCH /pulls/{n}`, `GET /commits/{sha}/pulls`, the reviewer-request endpoints, and the `pull_request` object of webhooks (OpenAPI: schemas `pull-request` and `pull-request-simple`, property `stack` -> `pull-request-stack`).

Schema (OpenAPI `components.schemas.pull-request-stack`; `nullable: true`, only `base` is `required`):

| Field | Type | Meaning (OpenAPI description) |
| --- | --- | --- |
| `id` | integer | ID of the stack the PR belongs to |
| `number` | integer | number of the stack (scoped to the repository; this is the `{stack_number}` of the stack endpoints) |
| `base.ref` | string | base ref of the stack, i.e. the trunk |
| `base.sha` | string (live: `null` is possible) | base SHA of the stack |
| `size` | integer | total number of pull requests in the stack |
| `position` | integer | one-based position of this PR in the stack, 1 is the bottom |

Absent stack, observed live: the `stack` key is **missing entirely** (not `null`). `GET repos/vercel/next.js/pulls/102896` and 100 other non-stacked PRs from `GET repos/vercel/next.js/pulls?state=all&per_page=100` have no `stack` key; the schema allows `null`, which was never observed. Model it as `Option<Stack>` with `#[serde(default)]`.

Present stack, `GET repos/vercel/next.js/pulls/102679`:

```json
"stack": {"base": {"ref": "canary", "sha": "f24f8fc8d794c6ab2cf101a64bbd0f75b65ea6c2"}, "id": 4595577, "number": 102823, "position": 3, "size": 4}
```

Observed behaviour (177 stacked PRs scanned over `GET repos/vercel/next.js/pulls?state=all&per_page=100&page=1..8`, compared with `GET /stacks`):

- The list endpoint returns the same `stack` object as the single-PR endpoint (5 of 5 compared PRs identical), so a pass that already lists open PRs learns stack membership with zero extra calls.
- `size` counts every layer still in the stack, merged and closed ones included (177 of 177 equal to `len(pull_requests)` in `GET /stacks`). Merged and closed PRs keep their `stack`.
- `position` equals the index in `GET /stacks` `pull_requests` plus one in 176 of 177 cases. The exception is a closed stack: PR 102644 reports `{"number": 102646, "size": 1, "position": 2, "base": {"ref": "canary", "sha": null}}`, so `position` can exceed `size`. Do not assume `1 <= position <= size`; use the order of `pull_requests` from the stack endpoint as the source of truth.
- `base.sha` is `null` when the stack is closed. All 53 `null` cases were merged PRs in a stack whose `open` is `false`. Every one of the 97 open PRs had a SHA. The OpenAPI marks `base.sha` as required and non-nullable, so the live API is looser than the schema; make the Rust field `Option<String>`.
- `stack.base.ref` is the trunk, while the PR's own `base.ref` is its direct parent branch (`GET repos/vercel/next.js/pulls/102679`: `stack.base.ref = canary`, `base.ref = storm-incremental-ts-build`). After the bottom layers merge, the lowest unmerged layer is retargeted to the trunk (see below), so there `base.ref == stack.base.ref`. The CI guide uses this as "lowest unmerged pull request" (https://docs.github.com/en/pull-requests/how-tos/merge-and-close-pull-requests/optimizing-ci-for-stacked-pull-requests).

## 2. `GET /repos/{owner}/{repo}/stacks`

Source: OpenAPI operation `pull-request-stacks/list`; REST docs.

| Parameter | Type | Notes |
| --- | --- | --- |
| `pull_request` | integer | "Filter to the stack containing this repository pull request number." |
| `per_page` | integer | default 30, max 100 |
| `page` | integer | default 1 |

Response: `200`, a JSON array of `pull-request-stack-minimal`.

```json
{
  "id": 4595577, "number": 102823, "node_id": "PRS_kwDOBC3Cis4ARh95",
  "url": "https://api.github.com/repos/vercel/next.js/stacks/102823",
  "base": {"ref": "canary"}, "open": true, "created_at": "2026-12-04T03:25:45Z",
  "pull_requests": [
    {"number": 102677, "state": "closed", "draft": false, "merged_at": "2026-12-04T15:14:40Z",
     "head": {"ref": "add-storm-test-runner-config", "sha": "865d2e43948115d8c12a45bf1bc48053f1bf3e61"}},
    {"number": 102678, "state": "open", "draft": false, "merged_at": null,
     "head": {"ref": "storm-incremental-ts-build", "sha": "b5618812702fa12288530244ff10bbdd82b4f8d9"}}
  ]
}
```

(`GET repos/vercel/next.js/stacks`, trimmed to two of four layers.)

Field types (OpenAPI `pull-request-stack-minimal`, all top-level fields and all layer fields required): `id` integer, `number` integer, `node_id` string, `url` uri, `base.ref` string, `open` boolean ("whether the stack has any open pull request; false when all pull requests are merged or closed"), `created_at` date-time; layer: `number` integer, `state` `"open"|"closed"`, `draft` boolean, `merged_at` date-time or null, `head.ref`, `head.sha`.

Layer entries here carry no base ref/sha, no title and no user. Use the detail endpoint for those.

Observed live:

- Pagination is page-based with a `Link` header: `GET repos/vercel/next.js/stacks` returned 30 items and `Link: <https://api.github.com/repositories/70107786/stacks?page=2>; rel="next", <...?page=16>; rel="last"`. The links use `/repositories/{id}/stacks`, not `/repos/{o}/{r}/stacks`. A repository with 12 stacks returned no `Link` header (`GET repos/github/gh-stack/stacks`).
- `per_page` above 100 is clamped to 100 (`per_page=101` and `per_page=1000` both returned 100 items). `per_page=0`, `-1` and `abc` silently fall back to 30. A page past the end returns `200 []` (`page=6` with `per_page=100` on a 455-stack repository).
- Order: stack `number` descending (455 of 455 consecutive items in order across 5 pages, no duplicates). `created_at` is not monotonic, so do not sort on it.
- No server-side state filter: `?state=open` is ignored (`GET repos/vercel/next.js/stacks?state=open&per_page=3` still reports 152 pages of 3, i.e. all 455 stacks, closed ones included). Filtering to open stacks means checking `open` client-side. In `vercel/next.js` 127 of 455 stacks are open.
- `open` is true exactly when some layer has `state == "open"` (455 of 455 consistent).
- `?pull_request=N`:
  - a stacked PR returns a one-element array: `?pull_request=102274` gives stack 102802; a merged layer also resolves: `?pull_request=102677` gives stack 102823;
  - an existing PR that is not stacked (`102896`), a nonexistent PR (`99999999`) and `0` all give `200 []`;
  - a non-integer is `422`: `{"message":"Validation Failed","errors":[{"value":"abc","resource":"Stack","field":"pull_request","code":"invalid"}],"documentation_url":"https://docs.github.com/rest/pulls/stacks#list-pull-request-stacks","status":"422"}`.
- A repository with no stacks, or with pull requests disabled (`GET repos/torvalds/linux/stacks`, `has_pull_requests: false`), returns `200 []`.
- Response headers: `Cache-Control: private, max-age=60, s-maxage=60`, an `ETag`. A request with `If-None-Match` returned `304 Not Modified` and did not decrement `X-RateLimit-Remaining`. The same holds for the detail endpoint.
- Documented statuses: 200, 404, and 422 ("validation failed, or the endpoint has been spammed") (REST docs).

## 3. `GET /repos/{owner}/{repo}/stacks/{stack_number}`

Source: OpenAPI operation `pull-request-stacks/get`; REST docs. `stack_number` is the stack's `number` (not its `id`, not a PR number: `GET repos/vercel/next.js/stacks/102274`, a PR number, is `404`).

Response `200`, same top-level fields as a list item but each layer is a richer object (`pull-request-stack-pull-request` = `pull-request-minimal` plus extras). `GET repos/vercel/next.js/stacks/102823`, one layer:

```json
{
  "url": "https://api.github.com/repos/vercel/next.js/pulls/102678",
  "id": 5597624497,
  "number": 102678,
  "head": {"ref": "storm-incremental-ts-build", "sha": "b561881...", "repo": {"id": 70107786, "url": "https://api.github.com/repos/vercel/next.js", "name": "next.js"}},
  "base": {"ref": "canary", "sha": "f24f8fc...", "repo": {"id": 70107786, "url": "https://api.github.com/repos/vercel/next.js", "name": "next.js"}},
  "node_id": "PR_kwDOBC3Cis8AAAABTaT4sQ",
  "title": "Speed up incremental Next.js TypeScript builds in Storm",
  "state": "open", "merged_at": null, "draft": false,
  "html_url": "https://github.com/vercel/next.js/pull/102678",
  "user": {"login": "schrockn", "id": 28738937, "node_id": "MDQ6VXNlcjI4NzM4OTM3", "type": "User", "site_admin": false}
}
```

(`user` trimmed to five keys; the real object has the usual simple-user fields.)

Layer fields (OpenAPI `pull-request-stack-pull-request`): from `pull-request-minimal` `id`, `number`, `url`, `head{ref,sha,repo{id,url,name}}`, `base{ref,sha,repo{id,url,name}}`; plus required `node_id`, `title`, `state` (`open|closed`), `merged_at` (nullable), `draft`, `html_url`, `user` (nullable simple user).

Not in a layer, so a pass cannot read these from the stack: `mergeable`, `mergeable_state`, `rebaseable`, `merged`, labels, reviews, checks, `author_association`, `auto_merge`. The watchdog already calls `GET /pulls/{n}` for `mergeable`/`mergeable_state` (`src/github.rs`, `get_pull_request`), so that remains one call per layer it needs to inspect.

Ordering: **bottom to top**. Evidence:

- OpenAPI create/add text: "Provide the pull request numbers from the bottom of the stack to the top"; the PR-level `position` description: "1 is the bottom of the stack".
- Live: `GET repos/vercel/next.js/stacks/102802` has `pull_requests` `[102801, 102274, 102314, 102322, 102424, 101304, 102413, 102414, 102415, 98678]`. PR numbers are not ascending (133 of 455 stacks are not ascending by number), yet each layer's `base.ref` equals the previous layer's `head.ref` and layer 1's `base.ref` is the trunk (`canary`). Each PR's own `stack.position` equals its index plus one (10 of 10 via `GET repos/vercel/next.js/pulls/{n}`).
- The list endpoint and the detail endpoint return the same order (`GET /stacks` item 102823 equals `GET /stacks/102823` order).
- gh-stack's `RemoteStack` documents "ordered PullRequests numbers (bottom to top)".

Content rules observed:

- Merged layers stay, with `state: "closed"` and `merged_at` set. Stack 102823: `102677` (closed, merged), `102678` (open), `102679` (open), `102681` (closed, **not** merged).
- After the bottom layer merges, the next layer's `base.ref` is the trunk again (`102678`: `base.ref = canary`) while the layer above still targets the layer below. This matches "the next unmerged pull request is automatically rebased to target the stack base directly" (https://docs.github.com/en/pull-requests/how-tos/merge-and-close-pull-requests/merging-stacked-pull-requests).
- A closed-not-merged layer stays in the stack, and "blocks all pull requests above it from being mergeable" (https://docs.github.com/en/pull-requests/how-tos/merge-and-close-pull-requests/troubleshooting-stacked-pull-requests#you-closed-a-pull-request-in-the-middle-of-the-stack). 20 of the 127 open `vercel/next.js` stacks contain a merged layer; one open stack has a merged layer above an unmerged one in the status string `MMMMMMMMOM`.
- Stacks of size 1 exist (51 of 455 in `vercel/next.js`, all closed) even though create requires at least two pull requests (they result from partial merges or unstacking).
- Detail has no `size` or `position` fields; `size` is `len(pull_requests)`.

Errors: unknown stack `404` (below). No `422`/`403` is documented for this endpoint (REST docs: 200, 404).

## 4. Mutation endpoints (the watchdog never calls them)

Source: OpenAPI operations `pull-request-stacks/create|add|unstack`; REST docs. None was called with credentials.

| Endpoint | Body | Success | Errors | Token permission |
| --- | --- | --- | --- | --- |
| `POST /repos/{o}/{r}/stacks` | `{"pull_requests": [int, ...]}`, 2 to 100 items, bottom to top; "Each pull request's base ref must match the previous pull request's head ref" | `201` full stack (same schema as detail) | `404`; `422` missing PR (`{"message":"Validation Failed","errors":[{"resource":"Stack","field":"pull_requests","code":"missing","value":[123]}]}`) or `"Pull requests must form a stack, where each PR's base ref is the previous PR's head ref"` | "Pull requests" repository permission: write |
| `POST /repos/{o}/{r}/stacks/{n}/add` | `{"pull_requests": [int, ...]}`, 1 to 100 items, only the new layers, from the current top upward; first new PR's base must be the current top PR's head | `200` full stack | `404`; `409` `{"message":"Stack is currently being modified"}`; `422` as above | write |
| `POST /repos/{o}/{r}/stacks/{n}/unstack` | none | `200` remaining stack (PRs that could not be removed, e.g. queued or merged, stay), or `204` when none remain and the stack is dissolved | `404`; `409` as above; `422` `{"message":"Pull requests in this stack cannot be removed"}` when every PR is locked | write |

What they say about what a stack is:

- Linear chain, same repository; cross-fork stacks are not supported (Stack rules: "Stacked pull requests require all branches to be in the same repository").
- Max 100 PRs per create or add call (OpenAPI `maxItems: 100`); no total cap is documented.
- `unstack` removes "the unmerged pull requests"; the troubleshooting page says it removes open, draft and closed PRs while merged and queued ones remain.
- Once every PR in a stack has merged the stack "is complete and can't be extended"; new branches start a new stack (https://docs.github.com/en/pull-requests/how-tos/merge-and-close-pull-requests/merging-stacked-pull-requests).

Unauthenticated calls are refused with `401`: `POST repos/vercel/next.js/stacks`, `.../stacks/102802/add`, `.../stacks/102802/unstack` all returned `{"message":"Requires authentication","documentation_url":"https://docs.github.com/rest","status":"401"}`.

## 5. Webhook payloads

Source: Webhook docs; APIs and webhooks reference; OpenAPI schema `webhook-pull-request-stacked` and the other `webhook-pull-request-*` schemas. **No live webhook delivery was captured** (it needs a repository whose hooks can be configured; out of scope for a read-only probe), so everything here is from documentation.

- The `pull_request` event gains an action `stacked`, described as "A pull request was added to a stack." Its payload parameters per the webhook docs: `stack` (`object or null`, "The stack information associated with a pull request"), `number` (integer, required), `pull_request` (object, required). The OpenAPI `webhook-pull-request-stacked` has `stack` as an optional top-level property and also `pull_request.stack`; its required list is `action, number, pull_request, repository, sender`.
- Per the APIs and webhooks reference, "GitHub adds a `stack` property to the `pull_request` object in webhook event payloads" for lifecycle events that happen while the PR is in a stack, "so apps can inspect the stack's target branch". The shape is the same `pull-request-stack` object as in section 1 (OpenAPI `$ref`).
- Inconsistency in the OpenAPI: `pull_request.stack` is declared for `assigned`, `labeled`, `synchronize`, `review_submitted`, `enqueued`, `locked`, etc., but not for `opened`, `closed`, `reopened`, `edited`, `converted_to_draft`, `ready_for_review` or `review_edited`. The prose says lifecycle events carry it. Treat presence on those events as unverified.
- There is no `unstacked` (or similar) action in the webhook docs or the OpenAPI. Leaving a stack is visible only as a GraphQL timeline event (`RemovedFromStackEvent`, see section 7).
- GitHub Actions exposes it as `github.event.pull_request.stack` (`number`, `size`, `position`, `base.ref`, `base.sha`), "present only when the pull request belongs to a stack" (CI guide above).
- The watchdog polls and never receives webhooks, so this section does not drive the Rust types.

## 6. Errors, observed live

| Situation | Request | Result |
| --- | --- | --- |
| Unknown stack number | `GET repos/vercel/next.js/stacks/99999999` | `404 {"message":"Not Found","documentation_url":"https://docs.github.com/rest/pulls/stacks#get-a-pull-request-stack","status":"404"}` |
| Stack number `0` | `GET repos/vercel/next.js/stacks/0` | same `404` |
| Non-integer stack number | `GET repos/vercel/next.js/stacks/abc` | same `404` (not 422) |
| PR number used as stack number | `GET repos/vercel/next.js/stacks/102274` | same `404` |
| Nonexistent repository | `GET repos/ilteoood/does-not-exist-xyz/stacks` and `.../stacks/1` | `404` with the matching `documentation_url` (`#list-pull-request-stacks`, `#get-a-pull-request-stack`) |
| PR not in a stack | `GET .../stacks?pull_request=102896` | `200 []`, not an error |
| Invalid filter | `GET .../stacks?pull_request=abc` | `422`, body in section 2 |
| Private repository, no credentials | `GET api.github.com/repos/ilteoood/base_sdk/stacks` and `.../stacks/1` | `404 Not Found` (the same as a missing repository), so a missing permission looks like a missing resource |
| Same private repository, token with `repo` | `GET repos/ilteoood/base_sdk/stacks` | `200 []` |
| Invalid token | `GET api.github.com/repos/vercel/next.js/stacks/102802` with `Authorization: Bearer ghp_invalid` | `401 {"message":"Bad credentials","documentation_url":"https://docs.github.com/rest","status":"401"}` |
| Unsupported API version | `X-GitHub-Api-Version: 2099-01-01` | `400 Bad Request`, "is not a supported version" |

Not reproduced:

- **Insufficient permission with a valid token.** A fine-grained token without "Pull requests: read" was not available to probe. The only evidence is that GitHub answers missing access to private resources with `404` (above) and documents `403` for rate limits.
- **Feature disabled on the repository.** Every one of 23 public repositories probed, including repositories with no stacks and with pull requests disabled (`torvalds/linux`), answered `GET /stacks` with `200 []`. gh-stack's source comment says "A 404 response indicates stacked PRs are not enabled for this repository" (`ListStacks` in `internal/github/github.go`), but a `404` was never observed here. The feature is available on `fpt` and `ghec` only (`data/features/pr-stacks.yml`), so GitHub Enterprise Server hosts will not serve these endpoints; the response there was not probed. A defensible client rule: `404` on `GET /stacks` for an otherwise readable repository means "no stack support", and PRs without a `stack` key are treated as unstacked.
- The OpenAPI lists only 404 for `GET /stacks/{n}` and 404/422 for the list. `403` is not listed for any stack endpoint, other than the generic rate-limit 403.

The existing `ensure_success` in `src/github.rs` maps 404 to "resource not found (check repository name/permissions)". A stack `404` carries the same body shape, so the stack calls will need their own handling rather than surfacing that generic error.

## 7. GraphQL (for comparison; the watchdog is REST-only)

Source: live introspection plus the APIs and webhooks reference ("GraphQL API is read-only for stacks; there are no stack mutations").

- `PullRequest.stack: PullRequestStack` and `PullRequest.stackEntry: PullRequestStackEntry`.
- `PullRequestStack` (Node): `id: ID!` (equals the REST `node_id`, e.g. `PRS_kwDOBC3Cis4ARh95`), `number: Int!`, `size: Int!`, `baseRefName: String!`, `entries(first,last,after,before): PullRequestStackEntryConnection!`.
- `PullRequestStackEntry` (Node): `position: Int!` ("1 is the closest to the base branch"), `pullRequest: PullRequest`, `stack: PullRequestStack`.
- Timeline items `AddedToStackEvent` and `RemovedFromStackEvent` (`pullRequest`, `actor`, `createdAt`, `stackId: BigInt`, `stackNumber: Int`).
- Live query on `vercel/next.js` PR 102679 returned the whole stack, in position order, with `state`, `isDraft`, `baseRefName`, `headRefName`, `mergeable` and `mergeStateStatus` for each layer, in one request of cost 1.

## 8. Permissions and token scopes

- REST docs, all three read-or-write pairs: fine-grained token types GitHub App user access tokens, GitHub App installation access tokens and fine-grained PATs; permission "Pull requests" repository permission, **read** for list and get, **write** for create, add and unstack. "This endpoint can be used without authentication or the aforementioned permissions if only public resources are requested" (list and get).
- Live: unauthenticated `curl https://api.github.com/repos/vercel/next.js/stacks/102802` returns `200` with `x-ratelimit-limit: 60`, resource `core`. Authenticated calls use the 5000/hour `core` bucket; a `304` revalidation is free.
- The `stack` field on the PR endpoints needs nothing beyond the existing PR read permission.
- Classic PATs: the REST docs list no classic scope for the stack endpoints. The classic token used here has `repo` and read both public and private repositories' stacks (`X-Accepted-OAuth-Scopes` was empty, so the header does not name a scope).
- This watchdog's documented token (README, "GitHub token permissions"): fine-grained "Pull requests: Read and write", "Contents: Read and write", "Metadata: Read-only", or classic `repo`/`public_repo`. That already covers every read call in this document and, for completeness, the mutation endpoints.
- API version: `src/github.rs` sends `X-GitHub-Api-Version: 2022-11-28`. The stack endpoints and the `stack` field work under it (`X-Github-Api-Version-Selected: 2022-11-28`), and `GET /stacks/102802` and `GET /stacks?per_page=5` return byte-identical bodies under `2022-11-28` and `2026-03-10`. The OpenAPI stack schemas are identical between the two version files. No version bump is needed for reads.

## 9. Consequences for the watchdog

These follow from the facts above and are for the follow-up tickets (#32, #34) to confirm.

- **Round trips per pass.** The watchdog already pages `GET /pulls?state=open&per_page=100` (`list_open_pull_requests`). Stack membership (`stack.number`, `position`, `size`, `base`) is already in those items. The ordered layers then cost 1 call per distinct stack number (`GET /stacks/{n}`), or one `GET /stacks?per_page=100` page per 100 repository stacks if the repository has many open stacks. The list includes every historical closed stack and cannot be filtered by state, so the per-stack call is usually cheaper. `?pull_request=N` is one call per PR and is never cheaper than `GET /stacks/{n}` once the stack number is known from the PR itself.
- **Conditional requests.** ETag revalidation returns `304` at no rate-limit cost, and stack responses are cacheable for 60 seconds (`Cache-Control: private, max-age=60`).
- **Types in `src/github.rs`.** `PullRequest` gains `stack: Option<PullRequestStack>`, where `PullRequestStack { id: u64, number: u64, base: { ref: String, sha: Option<String> }, size: u32, position: u32 }`. A new `Stack` type holds `id`, `number`, `node_id`, `base.ref`, `open`, `pull_requests`, each layer with `number`, `state` (`open|closed`), `draft`, `merged_at: Option<String>`, `head.{ref,sha}`, and optional `base`/`title`/`user` when read from the detail endpoint (the list endpoint's layers lack them). Merged and closed layers are present, so "all layers open" must be checked explicitly.
- **Layer order.** Use the order of `pull_requests`, bottom to top. Do not sort by PR number or trust `position` alone.

## 10. Adjacent findings that other tickets will need

Found while reading the OpenAPI; not part of this ticket's question.

- `PUT /repos/{o}/{r}/pulls/{n}/merge` (the endpoint `merge_pull_request` calls today) "does not support stacked pull requests or merging with a merge queue". The required API is `PUT /repos/{o}/{r}/pulls/{n}/merge-async` (`202` with a UUID, polled through `GET /pulls/{n}/merge-async/{uuid}`). "For a stacked pull request, the operation includes all open downstack pull requests", and "a stack merge request is atomic" (OpenAPI `pulls/merge-async`; APIs and webhooks reference). Branch protection and rules are evaluated when the merge runs, not on submit. This is documented only; it was not called.
- OpenAPI has no REST endpoint that rebases a stack. The only matching paths are `PUT /pulls/{n}/update-branch` (merges the base into the head branch). The "Rebase stack" button is a website feature ("triggers a server-side cascading rebase", https://docs.github.com/en/pull-requests/how-tos/create-pull-requests/managing-stacked-pull-requests), and `gh stack rebase` rebases locally with git. Both appear outside what a REST-only watchdog can call; this was derived from a search of all OpenAPI paths for `rebase`, so treat it as a negative result against the published description, not as proof that no private endpoint exists.
- Merge requirements per the Stack rules page: every layer below must also meet branch protection evaluated against the trunk, and the stack must have fully linear history.
