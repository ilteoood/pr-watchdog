# Live stacked pull request API responses

Recorded on 2026-12-05 (about 09:20-09:35 UTC) with `gh api`, authenticated as `ilteoood` with a classic token
(`X-Oauth-Scopes: gist, read:org, repo, workflow`; `X-Github-Api-Version-Selected: 2022-11-28`; the stacks and pulls endpoints answered with `X-Accepted-Oauth-Scopes: repo` or empty).
Research ticket: ilteoood/pr-watchdog#27.

## Repositories used

| Repository | Why |
| --- | --- |
| `ilteoood/pr-watchdog` | The only real repository named by the watchdog's own documentation (`README.md` "Running" example). It has 25 pull requests, all closed, and no stacks. |
| `ilteoood/repo`, `my-org/another-repo` | The values in `.env.example`; they are placeholders and answer `404` on `/stacks`. `WATCHED_REPOS` is not set anywhere on this machine, so no other watched repository could be discovered. |
| `cli/cli` | Public. Has an **open** stack (number 14928, 8 draft pull requests) and merged ones. Read-only: the token has no push access, so write endpoints answer `404`. |
| `fastify/fastify` | Public. Token has push access. Has a closed stack (number 7199, 3 closed unmerged pull requests); used to probe the merge endpoints on a closed stacked pull request. |
| `github/gh-stack` | Public. Used for stack list pagination (`Link` header). |

Where a payload is a `jq` projection of a long response, the request line says so; stack and error payloads are otherwise verbatim.

## 1. `GET /repos/{owner}/{repo}/pulls`

### 1a. Pull request that is in a stack

Repository `cli/cli`, URL `https://api.github.com/repos/cli/cli/pulls?state=open&per_page=100` -> `200 OK`, no `Link` header (65 open pull requests, 8 of them stacked, all in stack 14928).

Projection of the item for #14920 (`jq '.[]|select(.number==14920)|{number,state,draft,title,head:{ref:.head.ref,sha:.head.sha},base:{ref:.base.ref,sha:.base.sha},stack}'`):

```json
{"number":14920,"state":"open","draft":true,"title":"Add one-command account selection","head":{"ref":"williammartin-multiaccount-draft-01-account","sha":"2cbd5515878542a5125ec412045d2b3e365659b6"},"base":{"ref":"trunk","sha":"eeb44bc432c0107de002dadd34a61b4e2bd15882"},"stack":{"id":3003858,"number":14928,"base":{"ref":"trunk","sha":"eeb44bc432c0107de002dadd34a61b4e2bd15882"},"size":8,"position":1}}
```

The `stack` object of the other seven items has the same `id`, `number`, `base` and `size`; only `position` changes (2 to 8).

### 1b. Pull request that is not in a stack

Same URL and response. Item #15253, which has a non-default base branch (`bagtoad/ma-03-identity-store`) and is still **not** in a native stack:

```json
{"number":15253,"state":"open","draft":false,"title":"Add `gh auth identity` create, list, view, and delete commands","head":"bagtoad/ma-04-auth-identity-cmd","base":"bagtoad/ma-03-identity-store"}
```

The `stack` key is **absent** (`has("stack") == false`), not `null`. The key sets of a stacked and a non-stacked item differ by exactly `stack`:

```text
non-stacked: _links active_lock_reason assignee assignees author_association auto_merge base body closed_at comments_url commits_url created_at diff_url draft head html_url id issue_url labels locked merge_commit_sha merged_at milestone node_id number patch_url requested_reviewers requested_teams review_comment_url review_comments_url state statuses_url title updated_at url user
stacked:     (the same) + stack
```

`mergeable` and `mergeable_state` are not in the list payload at all, for stacked or not. They only appear on the single-pull-request endpoint (below).

### 1c. Watched repository

Repository `ilteoood/pr-watchdog`, URL `https://api.github.com/repos/ilteoood/pr-watchdog/pulls?state=all&per_page=100` -> `200 OK`, no `Link` header, 25 items, none with a `stack` key. Projection of the first item:

```json
{"number":25,"state":"closed","draft":false,"title":"deps(deps): bump the production-dependencies group across 1 directory with 2 updates","head":{"ref":"dependabot/cargo/production-dependencies-0b00990d39","sha":"2124f67b81287b70b2c7f92b4bd02e4673060dc2"},"base":{"ref":"main","sha":"6c3708e1af3bf791fbcf6daaae77044fbc33196a"},"merged_at":"2026-12-05T09:03:14Z"}
```

### 1d. Single pull request: `GET /repos/cli/cli/pulls/14920` -> `200 OK`

Projection `jq -c '{stack,mergeable,mergeable_state,draft}'`:

```json
{"stack":{"base":{"ref":"trunk","sha":"eeb44bc432c0107de002dadd34a61b4e2bd15882"},"id":3003858,"number":14928,"position":1,"size":8},"mergeable":false,"mergeable_state":"dirty","draft":true}
```

For a merged stacked pull request, `GET https://api.github.com/repos/cli/cli/pulls/15100` -> `200 OK`; the `stack.base.sha` is then `null`:

```json
{"number":15100,"state":"closed","merged":true,"stack":{"base":{"ref":"trunk","sha":null},"id":4090256,"number":15153,"position":1,"size":2},"mergeable":null,"mergeable_state":"unknown"}
```

For `ilteoood/pr-watchdog/pulls/25`, `has("stack")` is `false`.

**What this tells the implementation**

- Stack membership is the `stack` object on a pull request: `{id, number, base:{ref,sha}, size, position}`. Absent means "not in a stack"; do not test for `null`, and do not infer stacking from a non-default base branch (#15253 has one and is not stacked).
- `position` is 1-based and 1 is the bottom (base is the trunk); `size` is the layer count. This is already enough to order a stack from the list response, with no extra call.
- `stack.number` is the key for `GET /stacks/{stack_number}`. Stack numbers share the pull request number sequence (stack 14928 follows pull requests 14920-14927).
- The list never carries `mergeable_state`; the watchdog must keep fetching single pull requests for it.
- Neither watched repository exists in this API as a source of stacked pull requests: `ilteoood/pr-watchdog` has none today.

## 2. `GET /repos/{owner}/{repo}/stacks`

### 2a. Empty result, watched repository

`https://api.github.com/repos/ilteoood/pr-watchdog/stacks` -> `200 OK`, `Content-Length: 2`, no `Link` header:

```json
[]
```

### 2b. Repository that does not exist or is not visible

`https://api.github.com/repos/ilteoood/repo/stacks` and `https://api.github.com/repos/my-org/another-repo/stacks` -> `404 Not Found`:

```json
{"message":"Not Found","documentation_url":"https://docs.github.com/rest/pulls/stacks#list-pull-request-stacks","status":"404"}
```

### 2c. Populated, with an open stack

`https://api.github.com/repos/cli/cli/stacks` -> `200 OK` (14 stacks, one `open: true`). The list items are summaries, newest first (`created_at` descending), and omit the full pull request objects. Open stack summary header (`pull_requests` removed with `jq 'del(.pull_requests)'`):

```json
{"id":3003858,"number":14928,"node_id":"PRS_kwDODKw3uc4ALdXS","url":"https://api.github.com/repos/cli/cli/stacks/14928","base":{"ref":"trunk"},"open":true,"created_at":"2026-11-03T21:21:01Z"}
```

First entry of its `pull_requests` (list summaries carry only `number`, `state`, `draft`, `merged_at`, `head.ref`, `head.sha`):

```json
{"number":14920,"state":"open","draft":true,"merged_at":null,"head":{"ref":"williammartin-multiaccount-draft-01-account","sha":"2cbd5515878542a5125ec412045d2b3e365659b6"}}
```

A closed stack, verbatim and complete (`https://api.github.com/repos/github/gh-stack/stacks?per_page=2` first element):

```json
{"id":2453091,"number":580,"node_id":"PRS_kwDORKR9iM4AJW5j","url":"https://api.github.com/repos/github/gh-stack/stacks/580","base":{"ref":"main"},"open":false,"created_at":"2026-10-22T02:28:26Z","pull_requests":[{"number":578,"state":"closed","draft":false,"merged_at":"2026-10-22T20:27:03Z","head":{"ref":"skarim/test-improvements","sha":"175297de213e623a7df6d73d20de3e2eb4e00472"}},{"number":579,"state":"closed","draft":false,"merged_at":"2026-10-22T20:27:04Z","head":{"ref":"skarim/worktree-probe-optimizations","sha":"84d5c479bd047fad33fae65878b55e6f1ad3a20a"}}]}
```

### 2d. Pagination

`https://api.github.com/repos/github/gh-stack/stacks?per_page=2` -> `200 OK` (12 stacks in total):

```text
Link: <https://api.github.com/repositories/1151630728/stacks?per_page=2&page=2>; rel="next", <https://api.github.com/repositories/1151630728/stacks?per_page=2&page=6>; rel="last"
```

`...?per_page=2&page=6` -> `200 OK`:

```text
Link: <https://api.github.com/repositories/1151630728/stacks?per_page=2&page=5>; rel="prev", <https://api.github.com/repositories/1151630728/stacks?per_page=2&page=1>; rel="first"
```

`?state=open` is **silently ignored** (`https://api.github.com/repos/cli/cli/stacks?state=open` -> `200 OK`, 14 items, same as without it). There is no server-side filter on `open` that was found; filter client-side on `.open`. The default page size was not determined (no repository tried has more than 14 stacks).

**What this tells the implementation**

- `GET /stacks` is available with the same token and scopes the watchdog already needs (`repo`; no new scope appeared). An empty result is `200 []`, not `404`.
- A repository that has stacks enabled and none in use is indistinguishable from "feature never used": both give `200 []`. A `404` means the repository is unknown or invisible to the token, not that the feature is off.
- It is paginated by the usual `Link` header with `per_page` and `page`, so the existing `paginated` helper in `src/github.rs` applies.
- List entries are summaries and cannot be used to discover base shas, authors or titles; the `stack` field on `/pulls` items is the cheaper discovery path, `GET /stacks/{n}` the way to get the full layer list.
- Open stacks are not filterable server-side; closed ones dominate history, so list from `/pulls?state=open` rather than from `/stacks`.

## 3. `GET /repos/{owner}/{repo}/stacks/{stack_number}`

### 3a. Open stack of 8 layers

`https://api.github.com/repos/cli/cli/stacks/14928` -> `200 OK`, `Content-Type: application/json; charset=utf-8`. Top level, verbatim keys and values:

```json
{
  "id": 3003858,
  "number": 14928,
  "node_id": "PRS_kwDODKw3uc4ALdXS",
  "url": "https://api.github.com/repos/cli/cli/stacks/14928",
  "base": { "ref": "trunk" },
  "open": true,
  "created_at": "2026-11-03T21:21:01Z",
  "pull_requests": [ "... 8 items, see below" ]
}
```

Layer 1, verbatim (the other seven have the same keys):

```json
{
  "url": "https://api.github.com/repos/cli/cli/pulls/14920",
  "id": 5144521580,
  "number": 14920,
  "head": {
    "ref": "williammartin-multiaccount-draft-01-account",
    "sha": "2cbd5515878542a5125ec412045d2b3e365659b6",
    "repo": {
      "id": 212613049,
      "url": "https://api.github.com/repos/cli/cli",
      "name": "cli"
    }
  },
  "base": {
    "ref": "trunk",
    "sha": "eeb44bc432c0107de002dadd34a61b4e2bd15882",
    "repo": {
      "id": 212613049,
      "url": "https://api.github.com/repos/cli/cli",
      "name": "cli"
    }
  },
  "node_id": "PR_kwDODKw3uc8AAAABMqMrbA",
  "title": "Add one-command account selection",
  "state": "open",
  "merged_at": null,
  "draft": true,
  "html_url": "https://github.com/cli/cli/pull/14920",
  "user": {
    "login": "williammartin",
    "id": 1611510,
    "node_id": "MDQ6VXNlcjE2MTE1MTA=",
    "avatar_url": "https://avatars.githubusercontent.com/u/1611510?v=4",
    "gravatar_id": "",
    "url": "https://api.github.com/users/williammartin",
    "html_url": "https://github.com/williammartin",
    "followers_url": "https://api.github.com/users/williammartin/followers",
    "following_url": "https://api.github.com/users/williammartin/following{/other_user}",
    "gists_url": "https://api.github.com/users/williammartin/gists{/gist_id}",
    "starred_url": "https://api.github.com/users/williammartin/starred{/owner}{/repo}",
    "subscriptions_url": "https://api.github.com/users/williammartin/subscriptions",
    "organizations_url": "https://api.github.com/users/williammartin/orgs",
    "repos_url": "https://api.github.com/users/williammartin/repos",
    "events_url": "https://api.github.com/users/williammartin/events{/privacy}",
    "received_events_url": "https://api.github.com/users/williammartin/received_events",
    "type": "User",
    "user_view_type": "public",
    "site_admin": true
  }
}
```

Order and base chain of the eight layers (`jq '.pull_requests[]|{number,state,draft,base:.base.ref,head:.head.ref}'`, compacted):

```text
number  draft  base                                          head
14920   true   trunk                                         williammartin-multiaccount-draft-01-account
14921   true   williammartin-multiaccount-draft-01-account   williammartin-multiaccount-draft-02-repository
14922   true   williammartin-multiaccount-draft-02-repository williammartin-multiaccount-draft-03-directories
14923   true   williammartin-multiaccount-draft-03-directories williammartin-multiaccount-draft-04-owners
14924   true   williammartin-multiaccount-draft-04-owners    williammartin-multiaccount-draft-05-attribution
14925   true   williammartin-multiaccount-draft-05-attribution williammartin-multiaccount-draft-06-ssh
14926   true   williammartin-multiaccount-draft-06-ssh       williammartin-multiaccount-draft-07-explain
14927   true   williammartin-multiaccount-draft-07-explain   williammartin-multiaccount-draft-08-evaluation
```

### 3b. Unknown stack number

`https://api.github.com/repos/ilteoood/pr-watchdog/stacks/1` and `.../stacks/25` -> `404 Not Found`:

```json
{"message":"Not Found","documentation_url":"https://docs.github.com/rest/pulls/stacks#get-a-pull-request-stack","status":"404"}
```

**What this tells the implementation**

- `pull_requests` is ordered bottom to top: the first item is based on the trunk (`base.ref == stack.base.ref`), each next item's `base.ref` is the previous item's `head.ref`, and `/pulls` `stack.position` agrees (14920 is position 1). Array order can be trusted; no sorting by base chain is needed.
- Here the items are full pull request objects with `html_url`, `user`, `title`, `head.repo`, `base.sha`, unlike the list summaries. They carry `state`, `draft` and `merged_at` but not `mergeable_state`.
- `open` is a property of the whole stack, `false` once every layer is closed or merged. A stack can be open with only some layers merged; that case was not observed live.
- A missing stack is an ordinary `404`; treat it as a vanished stack, not an authorization problem.

## 4. `PUT /repos/{owner}/{repo}/pulls/{n}/merge` on a stacked pull request

Nothing was merged. Two probes were made on stacked pull requests the token cannot or must not merge.

### 4a. Closed, unmerged, conflicting stacked pull request (token has push access)

Repository `fastify/fastify`, pull request #7198 (state `closed`, `merged: false`, `mergeable: false`, `mergeable_state: dirty`, position 3 of 3 in stack 7199).
`PUT https://api.github.com/repos/fastify/fastify/pulls/7198/merge` (no body) -> `403 Forbidden`:

```json
{"message":"Merging stacked PRs via this endpoint is not supported. Use the asynchronous merge endpoint instead.","documentation_url":"https://docs.github.com/rest/pulls/pulls#merge-a-pull-request-asynchronously","status":"403"}
```

Afterwards, `GET /repos/fastify/fastify/pulls/7198` -> `{"merged":false,"state":"closed"}`.

### 4b. Draft stacked pull request, no push access

Repository `cli/cli`, pull request #14920 (open, draft, position 1 of 8). `PUT https://api.github.com/repos/cli/cli/pulls/14920/merge` -> `404 Not Found`. Same for `PUT https://api.github.com/repos/cli/cli/pulls/15100/merge`:

```json
{"message":"Not Found","documentation_url":"https://docs.github.com/rest/pulls/pulls#merge-a-pull-request","status":"404"}
```

This is the permission answer, not the stack answer; it says nothing about the stack.

### 4c. Control: not-stacked closed pull request

Repository `ilteoood/pr-watchdog`, pull request #24 (closed, unmerged). `PUT https://api.github.com/repos/ilteoood/pr-watchdog/pulls/24/merge` -> `405 Method Not Allowed`, `Content-Length: 170`:

```json
{"message":"Base branch was modified. Review and try the merge again.","documentation_url":"https://docs.github.com/rest/pulls/pulls#merge-a-pull-request","status":"405"}
```

### 4d. Unexpected result: merging an already-merged pull request returns `200`

Repository `ilteoood/pr-watchdog`, pull request #25. It was already merged (`merged_at: 2026-12-05T09:03:14Z`, listed that way **before** the probe), but it was picked as a probe target by mistake, on the assumption that a closed pull request is always refused. `PUT https://api.github.com/repos/ilteoood/pr-watchdog/pulls/25/merge` -> `200 OK`:

```json
{"sha":"b10ec03a08c370517c46cbc7dfee622c5978d6a2","merged":true,"message":"Pull Request successfully merged"}
```

Nothing changed: `merge_commit_sha` is the same `b10ec03a08c370517c46cbc7dfee622c5978d6a2` that the pre-probe listing carried, `merged_at` and `updated_at` (`2026-12-05T09:03:23Z`) are unchanged, `main` has no commit after `09:03:14Z`, and a following `GET .../pulls/25/merge` answers `204`.
The `/merge` call on an already-merged pull request is idempotent and reports the existing merge. A `closed` state alone is not a guarantee of refusal: `merged_at` must be checked first.

**What this tells the implementation**

- **The synchronous merge endpoint refuses stacked pull requests with `403`, and says so in the message**: `Merging stacked PRs via this endpoint is not supported. Use the asynchronous merge endpoint instead.` The watchdog must not call `/merge` on anything whose `stack` is present; it would be refused (and, for a ready pull request, the refusal must be expected rather than treated as a transient failure).
- The `403` is a plain status without a machine-readable code; match on status plus stack membership known from the `/pulls` payload, not on the message text.
- The refusal was observed on a closed pull request. The refusal for an open, ready, stacked pull request was **not** observed: no safe target existed (the only open stack with push access is `nearform/netsuite-google-workspace-dl-sync` #77, two ready pull requests; not probed because a success would have merged real work). The same message is expected but unconfirmed.
- Whether the stack check or the closed check fires first was observed once: the stack check, on a closed pull request.
- A `404` from `/merge` means no write permission (or no such pull request) and says nothing about stacks.

## 5. `PUT /repos/{owner}/{repo}/pulls/{n}/merge-async` on a pull request that cannot be merged

### 5a. Closed pull request (`ilteoood/pr-watchdog` #24, not stacked)

`PUT https://api.github.com/repos/ilteoood/pr-watchdog/pulls/24/merge-async` -> `400 Bad Request`, `Content-Length: 67`:

```json
{"status":"failed","details":{"message":"Pull request is closed."}}
```

### 5b. Closed stacked pull request (`fastify/fastify` #7198, position 3 of 3, token has push access)

`PUT https://api.github.com/repos/fastify/fastify/pulls/7198/merge-async` -> `400 Bad Request`, `Content-Length: 67`:

```json
{"status":"failed","details":{"message":"Pull request is closed."}}
```

Afterwards, the pull request was still `{"merged":false,"state":"closed"}`.

### 5c. No push access

`PUT https://api.github.com/repos/cli/cli/pulls/14920/merge-async` (draft stacked pull request) -> `404 Not Found`:

```json
{"message":"Not Found","documentation_url":"https://docs.github.com/rest/pulls/pulls#merge-a-pull-request-asynchronously","status":"404"}
```

**What this tells the implementation**

- The refusal body of `merge-async` has a **different shape** from every other endpoint here: `{"status":"failed","details":{"message":"..."}}`, with no top-level `message` and no `documentation_url`. An error type shaped `{message}` will not parse it; the message sits at `details.message`.
- The status for an unmergeable pull request is `400`, while `/merge` uses `405` (and `403` for stacked). The two endpoints cannot share error handling keyed on status.
- Draft, conflicting and not-ready pull requests on the asynchronous endpoint were **not** probed (no safe target with push access): only `closed` was. Their messages and statuses are unknown.
- The `404` on `merge-async` is the same permission answer as on `/merge`; its `documentation_url` points at the asynchronous endpoint, which confirms the route exists.
- The accepted (`2xx`) response of `merge-async` was deliberately not exercised; that belongs to the asynchronous-merge research ticket.

## Summary of answers to the ticket

- **Reachable?** Yes. `/pulls` carries `stack`, `/stacks` and `/stacks/{n}` answer `200`, with the token the watchdog already uses (classic `repo` scope). No new scope was needed.
- **For the watched repositories**: `ilteoood/pr-watchdog` answers `200 []` on `/stacks` and has no stacked pull request; the other `.env.example` repositories are placeholders (`404`). The feature is reachable but currently inert there. Stacked behaviour was therefore verified on public repositories (`cli/cli`, `fastify/fastify`, `github/gh-stack`).
- **Not verified**: the refusal of `/merge` on an open, ready stacked pull request; `merge-async` refusals other than `closed`; behaviour of fine-grained tokens (only a classic token was available); default page size of `/stacks`; a partially merged open stack.
