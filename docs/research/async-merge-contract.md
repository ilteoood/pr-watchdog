# The asynchronous merge API contract

Ticket: ilteoood/pr-watchdog#29. Researched 2026-12-05.

Endpoints:

- `PUT /repos/{owner}/{repo}/pulls/{pull_number}/merge-async` — operationId `pulls/merge-async`
- `GET /repos/{owner}/{repo}/pulls/{pull_number}/merge-async/{uuid}` — operationId `pulls/get-merge-async-result`

## Sources

| Id | Source |
| --- | --- |
| S1 | GitHub REST reference, "Merge a pull request asynchronously" and "Get the result of an asynchronous merge": <https://docs.github.com/en/rest/pulls/pulls#merge-a-pull-request-asynchronously> (API version `2026-03-10`) |
| S2 | The OpenAPI description the reference is generated from: <https://github.com/github/rest-api-description/blob/main/descriptions/api.github.com/api.github.com.json> (`info.version` 1.1.4, last touched by commit `eda9ff5eb228a9b9ff65ea6f0de0bc210dd48bd9`, 2026-12-04). Paths `/repos/{owner}/{repo}/pulls/{pull_number}/merge-async` and `.../merge-async/{uuid}`, schema `#/components/schemas/pull-request-merge-async-result`. |
| S3 | "Stacked pull requests APIs and webhooks": <https://github.com/github/docs/blob/main/content/pull-requests/reference/stacked-pull-requests-apis-and-webhooks.md> |
| S4 | "Stacked pull requests" reference: <https://github.com/github/docs/blob/main/content/pull-requests/reference/stacked-pull-requests.md> |
| S5 | "Merging stacked pull requests": <https://github.com/github/docs/blob/main/content/pull-requests/how-tos/merge-and-close-pull-requests/merging-stacked-pull-requests.md> |
| S6 | "Troubleshooting stacked pull requests": <https://github.com/github/docs/blob/main/content/pull-requests/how-tos/merge-and-close-pull-requests/troubleshooting-stacked-pull-requests.md> |
| S7 | "About stacked pull requests": <https://github.com/github/docs/blob/main/content/pull-requests/get-started/about-stacked-prs.md> |
| S8 | REST reference, "Merge a pull request" (the synchronous endpoint) and "Check if a pull request has been merged": <https://docs.github.com/en/rest/pulls/pulls#merge-a-pull-request> |
| L | Live API calls listed in [Live probes](#live-probes). All were made against `ilteoood/pr-watchdog`, on PR #24 (closed, not merged) and PR #25 (already merged), or on identifiers that do not exist. |

S3 to S7 are the Markdown sources of pages published at `https://docs.github.com/en/pull-requests/...`.

Everything marked **[live]** was observed in a real response. Everything marked **[docs]** is stated by the cited documentation and was not reproduced, because reproducing it needs a real merge. Everything marked **[unknown]** is not documented and could not be probed safely.

## 1. Request

`PUT .../merge-async`. The body is optional and nullable (S2). An empty body works [live: PR #25 and PR #24, no body].

| Field | Type | Meaning (S1/S2) | For a stack |
| --- | --- | --- | --- |
| `merge_method` | string: `merge`, `squash`, `rebase` | "The merge method to use for a direct merge. Only supported for direct merges." | [docs, S4] All three are supported for stacks, and the group lands as one atomic operation: `merge` makes one merge commit per pull request, `squash` one squashed commit per pull request, `rebase` replays the commits. |
| `commit_title` | string | "Title for the automatic commit message. Only supported for direct merges." | [unknown] No source says how a single title applies to a group of `n` pull requests. |
| `commit_message` | string | "Extra detail to append to automatic commit message. Only supported for direct merges." | [unknown] Same. |
| `sha` | string | "SHA that pull request head must match to allow merge. If not provided, the current head of the PR at the time of the request will be used; if the PR is pushed in between the merge being requested and being executed, the merge will be cancelled." | [unknown] Presumably the head of the pull request named in the URL; no source says so. Whether a push to a lower pull request cancels the request is not documented. |
| `merge_action` | string: `default`, `direct_merge`, `merge_queue` | `direct_merge` merges without a merge queue, `merge_queue` adds to a merge queue, `default` (also when omitted) uses a merge queue if one is configured for the target branch and merges directly otherwise. | [docs, S3/S5] A stack can be merged directly or queued; every pull request of the stack is queued in order. |
| `bypass_rules` | boolean, default `false` | "Whether to bypass repository rules that the authenticated actor is permitted to bypass." | [docs, S4] "only the bottom pull request can be merged this way. You cannot merge the whole stack with bypass rules." |

Notes:

- "Only supported for direct merges" (S2) means `merge_method`, `commit_title` and `commit_message` are ignored when the request ends up in a merge queue. The queue's own method applies. The response then reports `"merge_method": "default"` (S1, merge-queue example).
- **[live]** Request-body validation runs before the pull request state check: `merge_method=bogus` on the closed PR #24 returned `422`, not `400` (see [Failures](#3-failures)).
- Which pull request is requested decides how much merges: "every pull request in the stack up to and including the one you request is merged or queued to merge" (S3). "For a stacked pull request, the operation includes all open downstack pull requests" (S2). Merging the top pull request merges the whole stack; merging a mid-stack pull request merges it and everything below it, and the pull requests above stay open and retarget the stack base (S7).
- The legacy synchronous `PUT .../merge` "does not support stacked pull requests or merging with a merge queue" (S8), and "A stack cannot be merged with the legacy synchronous merge endpoints or mutations" (S3).
- Fine-grained token permission for both endpoints: "Contents" repository permission (write) (S1).

## 2. Accepted response and status endpoint

All four statuses share one envelope, schema `pull-request-merge-async-result` (S2): `{ "status": ..., "details": {...} }`. Both properties are required, and `additionalProperties` is `false` at both levels.

`status` is one of `pending`, `merged`, `enqueued`, `failed`.

### `details` shapes

| `status` | `details` fields | Required |
| --- | --- | --- |
| `pending` | `message` string, `uuid` string, `merge_method` enum `default`/`merge`/`squash`/`rebase`, `merge_action` enum `default`/`merge_queue`/`direct_merge`, `expected_head_sha` string, `bypass_rules` boolean (default `false`) | `message`, `uuid`, `merge_method`, `merge_action`, `expected_head_sha` |
| `merged` | `message` string, `sha` string (the merge commit OID, per S1) | both |
| `enqueued` | `message` string | `message` |
| `failed` | `message` string | `message` |

The merge id is `details.uuid`, a JSON **string** (a UUID, example `630b9d5e-3f2a-4f7e-8b0c-2d5f9a8c1e42`). The status path parameter is declared `type: string`. Note that the immediate response does not carry `bypass_rules` in the documented examples (S1) while the status response does; the schema marks it optional.

### The PUT responses (S1, S2)

| HTTP | `status` | When | Body |
| --- | --- | --- | --- |
| `202` | `pending` | "the merge request was accepted and will run in the background" | `{"status":"pending","details":{"message":"Merge request enqueued.","uuid":"…","merge_method":"squash","merge_action":"direct_merge","expected_head_sha":"…"}}` |
| `200` | `merged` | "the pull request was already merged" | `{"status":"merged","details":{"message":"Pull request is already merged.","sha":"…"}}` **[live, see §3]** |
| `200` | `enqueued` | "already in a merge queue" | `{"status":"enqueued","details":{"message":"Pull request is already in the merge queue."}}` [docs] |
| `409` | `pending` | "an existing merge request already enqueued for this pull request": returns that request's UUID and merge options | `{"status":"pending","details":{"message":"A merge request already exists for this pull request.","uuid":"…","merge_method":"squash","merge_action":"default","expected_head_sha":"…"}}` [docs] |
| `400` | `failed` | basic state check failed (closed, draft) | see §3 |
| `422` | none | validation failed | standard `validation_failed` error |
| `403`, `404` | none | forbidden, not found | standard error bodies |

### The status endpoint (S1, S2)

`GET .../merge-async/{uuid}` returns `200` with the same envelope, or `403`/`404`.

| What the caller wants to tell | Signal |
| --- | --- |
| In progress | `200`, `status: "pending"`; `details` echoes `uuid`, `merge_method`, `merge_action`, `expected_head_sha`, `bypass_rules` ("Merge request is in progress.") |
| Merged | `200`, `status: "merged"`; `details.sha` is the merge commit OID ("Pull request was merged.") |
| Enqueued | `200`, `status: "enqueued"` ("Pull request is in the merge queue.") |
| Failed | `200`, `status: "failed"`; `details.message` describes the failure (example: "Merge conflict: the pull request could not be merged.") |
| Not found | HTTP `404`, error body `{"message":"Not Found","documentation_url":"https://docs.github.com/rest/pulls/pulls#get-the-result-of-an-asynchronous-merge","status":"404"}` **[live]** |

Rules that follow from the documentation:

- A failed asynchronous merge is reported as **HTTP 200** with `status: "failed"`, not as an HTTP error. Only a failure of the *request* (state check) is an HTTP `400`. A caller that treats `2xx` as success must still read `status`.
- `enqueued` is final for merge-queue requests: "This result does not change when the merge queue later merges the pull request." To learn the eventual outcome, call "check if a pull request has been merged": `GET .../pulls/{n}/merge`, `204` if merged, `404` if not (S1, S8). That `404` also means "not merged yet", so it cannot tell a missing pull request apart.
- Retention: "The result of an asynchronous merge request is retained for 24 hours after its most recent update. After this window the request expires and this endpoint returns a `404`" (S1). So `404` means any of: expired UUID, a UUID that never existed, a UUID that belongs to another pull request, a pull request that does not exist. **[live]** A well-formed UUID that never existed, a malformed id (`not-a-uuid`), and a non-existent pull request number all returned the identical `404` body. Nothing distinguishes "expired" from "never existed".
- The UUID is scoped to the pull request in the URL (the path carries `pull_number`). The documentation does not say whether polling a stack's UUID under a different pull request of the same stack works. [unknown]

## 3. Failures

| Case | What happens | Source |
| --- | --- | --- |
| Pull request closed (not merged) | `400`, `{"status":"failed","details":{"message":"Pull request is closed."}}`. Returned for an empty body, with `merge_method=squash` + `merge_action=direct_merge`, and without the API version header (then `X-GitHub-Api-Version-Selected: 2022-11-28`; the endpoint works unversioned). | **[live]** PR #24 |
| Pull request already merged | `200`, `{"status":"merged","details":{"message":"Pull request is already merged.","sha":"b10ec03a08c370517c46cbc7dfee622c5978d6a2"}}`. `sha` is the merge commit of PR #25 (the repository HEAD of `main` at the time). Same result with `merge_method=squash` in the body (body ignored). It is an idempotent no-op, not an error. | **[live]** PR #25 |
| Pull request not mergeable at request time: draft | `400` with `status: "failed"` and a message; "closed, or still a draft" are named as the basic state checks. Draft message text not observed. | [docs] S2 description; [unknown] exact text |
| Invalid body, e.g. unknown `merge_method` | `422`, `{"message":"Invalid request.\n\nInvalid property /merge_method: `bogus` is not a possible value. Must be one of the following: merge, squash, rebase.","documentation_url":"https://docs.github.com/rest/pulls/pulls#merge-a-pull-request-asynchronously","status":"422"}`. Evaluated before the closed check. | **[live]** PR #24 |
| Pull request does not exist | `404`, `{"message":"Not Found","documentation_url":"https://docs.github.com/rest/pulls/pulls#merge-a-pull-request-asynchronously","status":"404"}` | **[live]** PR #999999 |
| Merge conflict, unmergeable stack (non-linear, lower pull request lacking approval or checks), branch protection or repository rule blocking the merge | **Not refused at request time.** "Branch protection rules and repository rules are not run at this stage, only basic pull request state checks are performed" (S2). "Branch protection and repository rules are evaluated later, when the merge actually runs, and a rule failure is reported as a failed result while polling" (S3). So the PUT returns `202 pending`, and the failure arrives as `200 {"status":"failed","details":{"message":"…"}}` from the status endpoint. The message text for a rule or stack-mergeability failure is not documented. The only documented `failed` message is the conflict example above. | [docs] S2, S3; [unknown] message text |
| Existing pending request for the same pull request | `409` with the existing request's `uuid` and options | [docs] S1 |
| Token without access | `403` | [docs] S1 |

I did not find, and could not safely provoke, a live example of: a draft pull request, a conflicting pull request, a pull request blocked by branch protection, or any stacked pull request. No open pull request can be used for that without risking a merge, and `ilteoood/pr-watchdog` currently has no stacks (`GET /repos/ilteoood/pr-watchdog/stacks` returned `200 []`, **[live]**). The sync endpoint's `405 "Pull Request is not mergeable"` (S8) is the sync equivalent and must not be assumed for the async one: the async endpoint never returns `405` in its documented codes.

## 4. Stack behaviour

- It is the **required** API for stacked pull requests: "This is the required API for merging stacked pull requests. For a stacked pull request, the operation includes all open downstack pull requests." (S2)
- Scope of one request: the requested pull request plus every unmerged pull request below it; the groups must be contiguous from the lowest unmerged pull request, and "You cannot merge a mid-stack pull request in isolation" (S5).
- Merge preconditions, evaluated when the merge runs: the pull request and all below it meet the stack base's branch protection (reviews, checks, CODEOWNERS) and the stack has fully linear history (S4, S5). A non-linear stack must be rebased first ("Rebase stack").
- Merge queue: "All pull requests in the stack are added to the queue in the correct order. If a pull request is removed or ejected from the queue, all pull requests above it in the stack are also removed." (S4)
- After a successful merge the next unmerged pull request is automatically rebased onto the stack base (S5).
- Cross-fork stacks are not supported (S4, S6).
- A pull request carries a `stack` object when it belongs to a stack (schema `pull-request-stack`, present on `pull-request` and `pull-request-simple`, S2). **[live]** PR #25, a non-stacked pull request, has no `stack` key in its REST resource.

### Atomicity

Documented answer: **yes, atomic.** "A stack merge request is atomic, meaning either the whole group of pull requests merges, or is added to the merge queue, or none of it is." (S3). "In each case, the pull requests land as a single atomic operation" (S4). "The selected pull request and all unmerged pull requests below it land on the base branch together as a single operation" (S5).

**Conflicting statement in the same documentation set.** S6, "Merging stopped partway through the stack": "Pre-merge checks run before any merge, but a merge can still fail. … If a failure occurs part way through, merging stops at that pull request. Pull requests below it that merged successfully remain landed on the base branch. The failed pull request and the pull requests above it stay open." That describes a partial result, which S3/S4/S5 deny. I found no source that reconciles them, and the behaviour could not be reproduced without a real merge. **A caller must not assume all-or-nothing on the strength of the documentation alone**: after a `failed` result, re-read the stack (`GET /repos/{owner}/{repo}/stacks/{stack_number}`, which lists each member's `state` and `merged_at`) before concluding nothing landed. The stack reading endpoints are in S2 (`pull-request-stacks/get`, `pull-request-stacks/list`).

## 5. What the immediate response alone tells a caller

| Immediate response | Conclusion that is safe | Conclusion that is NOT safe |
| --- | --- | --- |
| `202 pending` + `details.uuid` | The request passed the basic state checks (open, not draft, valid body) and was queued. `merge_method`/`merge_action` show what GitHub resolved, `expected_head_sha` what it will require. | That the stack is mergeable, that approvals/checks/rules are satisfied, that the stack is linear, or that anything will merge. All of those are evaluated later and surface only through polling. |
| `200 merged` | The pull request is already merged; `details.sha` is its merge commit. Nothing was changed by this call. | That *this* call merged it. |
| `200 enqueued` | The pull request is already in a merge queue. | That it has merged. |
| `409 pending` | Another request for the same pull request is pending. `details.uuid` is the one to poll. | That this request's body was applied; the existing request's options win. |
| `400 failed` | A basic state check failed (closed, draft). Terminal for this attempt; no merge request exists. | That branch protection, rules or the stack are fine: those are not run at this stage. |
| `422` | The body is invalid (nothing was created). | |
| `403` / `404` | No permission / pull request or repository not visible. | |

Consequence for the "the request's own response is the signal" decision: the response is a reliable signal only for refusal of basic state (`400`), for an already-final state (`200`) and for acceptance (`202`/`409`). A `202` is not a promise to merge. Branch-protection, rule, conflict and stack-linearity refusals are never visible in the PUT response; they appear only as `status: "failed"` on the status endpoint, within the 24-hour retention window, or are absent entirely if the caller never polls. Reading the pull request afterwards (`merged`/`merged_at`, or `GET .../pulls/{n}/merge` → `204`) is the only retention-independent confirmation, and the only one for a merge-queue `enqueued` result.

## 6. Open questions that could not be settled without a real merge

1. How `commit_title` and `commit_message` apply to a stack of `n` pull requests.
2. Whether `sha` must match only the requested pull request's head, and what happens on a push to a lower pull request between request and execution.
3. Which pull request's merge commit `details.sha` carries on a stack merge.
4. The exact `failed` message for a branch protection or repository rule block, a draft, and a non-mergeable or non-linear stack.
5. Whether the stack merge is truly all-or-nothing (S3/S4/S5) or can stop part-way (S6).
6. Whether one UUID can be polled under any pull request of the stack, or only the one that was requested.

## Live probes

All with `gh api`, authenticated as `ilteoood`, header `X-GitHub-Api-Version: 2026-03-10` unless noted. Only closed or merged pull requests were targeted with `PUT`, so none could merge anything.

| # | Request | Result |
| --- | --- | --- |
| 1 | `PUT /repos/ilteoood/pr-watchdog/pulls/24/merge-async` (no body) | `400` `{"status":"failed","details":{"message":"Pull request is closed."}}` |
| 2 | same, body `merge_method=squash`, `merge_action=direct_merge` | `400`, same body |
| 3 | same as 1, no version header | `400`, same body, `X-GitHub-Api-Version-Selected: 2022-11-28` |
| 4 | same as 1, body `merge_method=bogus` | `422`, message quoted in §3 |
| 5 | `PUT .../pulls/25/merge-async` (no body) | `200` `{"status":"merged","details":{"message":"Pull request is already merged.","sha":"b10ec03a08c370517c46cbc7dfee622c5978d6a2"}}` |
| 6 | same, body `merge_method=squash` | `200`, same body |
| 7 | `GET .../pulls/24/merge-async/630b9d5e-3f2a-4f7e-8b0c-2d5f9a8c1e42` | `404` `{"message":"Not Found","documentation_url":"https://docs.github.com/rest/pulls/pulls#get-the-result-of-an-asynchronous-merge","status":"404"}` |
| 8 | `GET .../pulls/24/merge-async/not-a-uuid` | `404`, same body |
| 9 | `GET .../pulls/999999/merge-async/630b9d5e-…` | `404`, same body |
| 10 | `PUT .../pulls/999999/merge-async` | `404` `{"message":"Not Found","documentation_url":"https://docs.github.com/rest/pulls/pulls#merge-a-pull-request-asynchronously","status":"404"}` |
| 11 | `GET /repos/ilteoood/pr-watchdog/stacks` | `200 []` |
| 12 | `GET /repos/ilteoood/pr-watchdog/pulls/25` | no `stack` key in the resource |

The sibling findings file `docs/research/live-stack-api.md` (ticket #27, branch `research/live-stack-api`) was not available: `git fetch origin research/live-stack-api` failed with "couldn't find remote ref". Nothing here depends on it.
