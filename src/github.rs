use anyhow::{anyhow, Context, Result};
use reqwest::{header, Client, StatusCode, Url};
use serde::Deserialize;

use crate::config::Repo;

const API_BASE: &str = "https://api.github.com";
const USER_AGENT: &str = concat!("pr-watchdog/", env!("CARGO_PKG_VERSION"));

/// Merge method used when merging a pull request.
#[derive(Debug, Clone, Copy, Default)]
pub enum MergeMethod {
    #[default]
    Merge,
    Squash,
    Rebase,
}

impl MergeMethod {
    pub fn as_str(&self) -> &'static str {
        match self {
            MergeMethod::Merge => "merge",
            MergeMethod::Squash => "squash",
            MergeMethod::Rebase => "rebase",
        }
    }
}

impl std::fmt::Display for MergeMethod {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}", self.as_str())
    }
}

/// What GitHub answered when asked to merge a stack.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MergeOutcome {
    /// GitHub accepted the merge request; the stack is being merged.
    Pending,
    /// The stack was already merged.
    Merged,
    /// A merge request for this stack is already in flight.
    InFlight,
    /// GitHub refused the merge.
    Refused(String),
}

/// The body of an asynchronous merge response.
#[derive(Debug, Deserialize)]
struct MergeRequestBody {
    #[serde(default)]
    status: String,
    #[serde(default)]
    details: Option<MergeRequestDetails>,
}

/// The details of an asynchronous merge response.
#[derive(Debug, Deserialize)]
struct MergeRequestDetails {
    #[serde(default)]
    message: Option<String>,
}

/// A thin GitHub REST API client tailored to the watchdog's needs.
#[derive(Clone)]
pub struct GitHubClient {
    client: Client,
    base_url: String,
    merge_method: MergeMethod,
}

/// Minimal representation of a pull request from the list endpoint.
#[derive(Debug, Deserialize)]
pub struct PullRequest {
    pub number: u64,
    pub title: String,
    #[serde(default)]
    pub draft: bool,
    /// The native stack the pull request belongs to, when it is a stack member.
    #[serde(default)]
    pub stack: Option<PullRequestStack>,
}

/// The native stack a pull request belongs to.
#[derive(Debug, Deserialize)]
pub struct PullRequestStack {
    pub number: u64,
}

/// A native stack with its layers ordered bottom to top.
#[derive(Debug, Deserialize)]
pub struct Stack {
    pub number: u64,
    pub pull_requests: Vec<StackLayer>,
}

/// One pull request of a native stack.
#[derive(Debug, Deserialize)]
pub struct StackLayer {
    pub number: u64,
    /// "open" or "closed".
    pub state: String,
    #[serde(default)]
    pub draft: bool,
    #[serde(default)]
    pub merged_at: Option<String>,
    pub user: Option<User>,
    /// The branch this layer is based on.
    pub base: LayerBase,
    /// The branch this layer's changes live on.
    pub head: LayerHead,
}

/// The branch a layer is based on.
#[derive(Debug, Deserialize)]
pub struct LayerBase {
    #[serde(rename = "ref")]
    pub branch: String,
}

/// The branch a layer's changes live on.
#[derive(Debug, Deserialize)]
pub struct LayerHead {
    pub sha: String,
}

/// The commits one branch is behind another one by.
#[derive(Debug, Deserialize)]
struct Comparison {
    behind_by: u32,
}

impl StackLayer {
    /// The layer is open: it can still be merged or updated.
    pub fn is_open(&self) -> bool {
        self.state == "open"
    }

    /// The layer is already merged. GitHub reports a merged pull request as closed.
    pub fn is_merged(&self) -> bool {
        self.merged_at.is_some()
    }
}

/// Detailed pull request info including merge state.
#[derive(Debug, Deserialize)]
pub struct PullRequestDetail {
    #[serde(default)]
    pub draft: bool,
    /// Whether GitHub considers the PR mergeable. `None` while still computing.
    pub mergeable: Option<bool>,
    /// e.g. "clean", "behind", "blocked", "dirty", "unstable", "unknown".
    #[serde(default)]
    pub mergeable_state: String,
    pub user: User,
}

#[derive(Debug, Deserialize)]
pub struct User {
    pub login: String,
}

/// A pull request review.
#[derive(Debug, Deserialize)]
pub struct Review {
    pub user: Option<User>,
    /// "APPROVED", "CHANGES_REQUESTED", "COMMENTED", "DISMISSED", "PENDING".
    pub state: String,
}

/// A comment on the pull request's issue timeline.
#[derive(Debug, Deserialize)]
pub struct IssueComment {
    #[serde(default)]
    pub body: String,
    pub user: User,
}

/// A commit reachable from the pull request branch.
#[derive(Debug, Deserialize)]
pub struct PullRequestCommit {
    /// The GitHub account linked to the commit author, when there is one.
    pub author: Option<User>,
    pub commit: Commit,
}

#[derive(Debug, Deserialize)]
pub struct Commit {
    pub author: Option<GitAuthor>,
}

#[derive(Debug, Deserialize)]
pub struct GitAuthor {
    pub name: Option<String>,
}
impl GitHubClient {
    pub fn new(token: &str, merge_method: MergeMethod) -> Result<Self> {
        Self::with_base_url(API_BASE, token, merge_method)
    }

    /// Build a client that talks to a custom API base URL, so a test can point
    /// it at a stub server.
    pub fn with_base_url(base_url: &str, token: &str, merge_method: MergeMethod) -> Result<Self> {
        let mut headers = header::HeaderMap::new();
        let mut auth = header::HeaderValue::from_str(&format!("Bearer {token}"))
            .context("invalid GITHUB_TOKEN value")?;
        auth.set_sensitive(true);
        headers.insert(header::AUTHORIZATION, auth);
        headers.insert(
            header::ACCEPT,
            header::HeaderValue::from_static("application/vnd.github+json"),
        );
        headers.insert(
            "X-GitHub-Api-Version",
            header::HeaderValue::from_static("2022-11-28"),
        );

        let client = Client::builder()
            .user_agent(USER_AGENT)
            .default_headers(headers)
            .build()
            .context("failed to build HTTP client")?;

        Ok(Self {
            client,
            base_url: base_url.trim_end_matches('/').to_string(),
            merge_method,
        })
    }

    /// Return the login of the authenticated user.
    pub async fn authenticated_login(&self) -> Result<String> {
        let url = format!("{}/user", self.base_url);
        let resp = self.client.get(&url).send().await?;
        let resp = ensure_success(resp).await?;
        let user: User = resp
            .json()
            .await
            .context("failed to parse /user response")?;
        Ok(user.login)
    }

    /// List all open pull requests for a repository, following pagination.
    pub async fn list_open_pull_requests(&self, repo: &Repo) -> Result<Vec<PullRequest>> {
        self.paginated("pull request list", |page| {
            format!(
                "{}/repos/{}/{}/pulls?state=open&per_page=100&page={page}",
                self.base_url, repo.owner, repo.name
            )
        })
        .await
    }

    /// Fetch detailed information for a single pull request.
    pub async fn get_pull_request(&self, repo: &Repo, number: u64) -> Result<PullRequestDetail> {
        let url = format!(
            "{}/repos/{}/{}/pulls/{number}",
            self.base_url, repo.owner, repo.name
        );
        let resp = self.client.get(&url).send().await?;
        let resp = ensure_success(resp).await?;
        resp.json()
            .await
            .context("failed to parse pull request detail")
    }

    /// Fetch a native stack with its layers ordered bottom to top.
    pub async fn get_stack(&self, repo: &Repo, stack_number: u64) -> Result<Stack> {
        let url = format!(
            "{}/repos/{}/{}/stacks/{stack_number}",
            self.base_url, repo.owner, repo.name
        );
        let resp = self.client.get(&url).send().await?;
        let resp = ensure_success(resp).await?;
        resp.json().await.context("failed to parse stack")
    }

    /// List reviews for a pull request.
    pub async fn list_reviews(&self, repo: &Repo, number: u64) -> Result<Vec<Review>> {
        let url = format!(
            "{}/repos/{}/{}/pulls/{number}/reviews?per_page=100",
            self.base_url, repo.owner, repo.name
        );
        let resp = self.client.get(&url).send().await?;
        let resp = ensure_success(resp).await?;
        resp.json().await.context("failed to parse reviews")
    }

    /// Merge a pull request. Returns true on success.
    pub async fn merge_pull_request(&self, repo: &Repo, number: u64) -> Result<()> {
        let url = format!(
            "{}/repos/{}/{}/pulls/{number}/merge",
            self.base_url, repo.owner, repo.name
        );
        let resp = self
            .client
            .put(&url)
            .json(&serde_json::json!({ "merge_method": self.merge_method.as_str() }))
            .send()
            .await?;
        ensure_success(resp).await?;
        Ok(())
    }

    /// Ask GitHub to merge a whole stack: the pull request and every open
    /// layer below it in the same stack land together.
    pub async fn merge_stack(&self, repo: &Repo, number: u64) -> Result<MergeOutcome> {
        let url = format!(
            "{}/repos/{}/{}/pulls/{number}/merge-async",
            self.base_url, repo.owner, repo.name
        );
        let resp = self
            .client
            .put(&url)
            .json(&serde_json::json!({ "merge_method": self.merge_method.as_str() }))
            .send()
            .await?;
        let status = resp.status();
        if status == StatusCode::CONFLICT {
            return Ok(MergeOutcome::InFlight);
        }
        if status == StatusCode::BAD_REQUEST {
            let body = resp.text().await.unwrap_or_default();
            let message = serde_json::from_str::<MergeRequestBody>(&body)
                .ok()
                .and_then(|body| body.details.and_then(|details| details.message))
                .unwrap_or(body);
            return Ok(MergeOutcome::Refused(message));
        }
        let resp = ensure_success(resp).await?;
        let body: MergeRequestBody = resp
            .json()
            .await
            .context("failed to read the merge response")?;
        Ok(match body.status.as_str() {
            "merged" => MergeOutcome::Merged,
            "failed" => MergeOutcome::Refused(
                body.details
                    .and_then(|details| details.message)
                    .unwrap_or_else(|| "GitHub refused the merge".to_string()),
            ),
            _ => MergeOutcome::Pending,
        })
    }

    /// Update a pull request branch with the latest base branch using GitHub's
    /// update-branch API (no local clone required).
    pub async fn update_branch(&self, repo: &Repo, number: u64) -> Result<()> {
        let url = format!(
            "{}/repos/{}/{}/pulls/{number}/update-branch",
            self.base_url, repo.owner, repo.name
        );
        let resp = self
            .client
            .put(&url)
            .header(header::CONTENT_LENGTH, "0")
            .send()
            .await?;
        ensure_success(resp).await?;
        Ok(())
    }

    /// The commits a branch is behind another one by.
    pub async fn commits_behind(&self, repo: &Repo, base: &str, head: &str) -> Result<u32> {
        let mut url = Url::parse(&format!(
            "{}/repos/{}/{}/compare",
            self.base_url, repo.owner, repo.name
        ))?;
        url.path_segments_mut()
            .map_err(|_| anyhow!("invalid compare reference: {base}...{head}"))?
            .push(&format!("{base}...{head}"));

        let resp = self.client.get(url).send().await?;
        let resp = ensure_success(resp).await?;
        let comparison: Comparison = resp
            .json()
            .await
            .context("failed to read the branch comparison")?;
        Ok(comparison.behind_by)
    }

    /// List every comment on a pull request's issue timeline, oldest first.
    pub async fn list_issue_comments(&self, repo: &Repo, number: u64) -> Result<Vec<IssueComment>> {
        self.paginated("pull request comments", |page| {
            format!(
                "{}/repos/{}/{}/issues/{number}/comments?per_page=100&page={page}",
                self.base_url, repo.owner, repo.name
            )
        })
        .await
    }

    /// List every commit reachable from the pull request branch.
    pub async fn list_pull_request_commits(
        &self,
        repo: &Repo,
        number: u64,
    ) -> Result<Vec<PullRequestCommit>> {
        self.paginated("pull request commits", |page| {
            format!(
                "{}/repos/{}/{}/pulls/{number}/commits?per_page=100&page={page}",
                self.base_url, repo.owner, repo.name
            )
        })
        .await
    }

    /// Post a comment on the pull request's issue timeline.
    pub async fn create_issue_comment(&self, repo: &Repo, number: u64, body: &str) -> Result<()> {
        let url = format!(
            "{}/repos/{}/{}/issues/{number}/comments",
            self.base_url, repo.owner, repo.name
        );
        let resp = self
            .client
            .post(&url)
            .json(&serde_json::json!({ "body": body }))
            .send()
            .await?;
        ensure_success(resp).await?;
        Ok(())
    }

    /// Collect every page of a list endpoint, stopping at the first partial page.
    async fn paginated<T: serde::de::DeserializeOwned>(
        &self,
        resource: &str,
        url_for_page: impl Fn(u32) -> String,
    ) -> Result<Vec<T>> {
        let mut all = Vec::new();
        let mut page = 1u32;
        loop {
            let resp = self.client.get(url_for_page(page)).send().await?;
            let resp = ensure_success(resp).await?;
            let batch: Vec<T> = resp
                .json()
                .await
                .with_context(|| format!("failed to parse {resource} page {page}"))?;
            let len = batch.len();
            all.extend(batch);
            if len < 100 {
                break;
            }
            page += 1;
        }
        Ok(all)
    }
}

/// Determine whether the authenticated user approved the pull request.
pub fn user_approved(reviews: &[Review], login: &str) -> bool {
    // The latest review state per user wins; iterate in order and track.
    let mut approved = false;
    for review in reviews {
        if review.user.as_ref().map(|u| u.login.as_str()) == Some(login) {
            match review.state.as_str() {
                "APPROVED" => approved = true,
                "CHANGES_REQUESTED" | "DISMISSED" => approved = false,
                _ => {}
            }
        }
    }
    approved
}

/// Determine whether any of the given trusted logins approved the pull request.
/// The latest review state for each login wins, and `CHANGES_REQUESTED` or
/// `DISMISSED` clears any prior approval by that same login.
pub fn trusted_users_approved(reviews: &[Review], trusted_logins: &[String]) -> bool {
    trusted_logins
        .iter()
        .any(|login| user_approved(reviews, login))
}

/// Convert an unsuccessful response into a descriptive error.
async fn ensure_success(resp: reqwest::Response) -> Result<reqwest::Response> {
    let status = resp.status();
    if status.is_success() {
        return Ok(resp);
    }
    let url = resp.url().to_string();
    let body = resp.text().await.unwrap_or_default();
    let message = match status {
        StatusCode::UNAUTHORIZED => "authentication failed (check GITHUB_TOKEN)".to_string(),
        StatusCode::FORBIDDEN => format!("forbidden (rate limit or insufficient scope): {body}"),
        StatusCode::NOT_FOUND => {
            "resource not found (check repository name/permissions)".to_string()
        }
        _ => body,
    };
    Err(anyhow!(
        "GitHub API request to {url} failed with {status}: {message}"
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use wiremock::matchers::{method, path};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    fn user(login: &str) -> Option<User> {
        Some(User {
            login: login.to_string(),
        })
    }

    fn review(login: &str, state: &str) -> Review {
        Review {
            user: user(login),
            state: state.to_string(),
        }
    }

    fn make_reviews(reviews: &[(&str, &str)]) -> Vec<Review> {
        reviews
            .iter()
            .map(|(login, state)| review(login, state))
            .collect()
    }

    #[test]
    fn user_approved_no_reviews() {
        assert!(!user_approved(&[], "alice"));
    }

    #[test]
    fn user_approved_only_comments() {
        let reviews = make_reviews(&[("alice", "COMMENTED")]);
        assert!(!user_approved(&reviews, "alice"));
    }

    #[test]
    fn user_approved_multiple_reviews_takes_latest_approved() {
        // Alice first commented, then approved — latest state wins
        let reviews = make_reviews(&[("alice", "COMMENTED"), ("alice", "APPROVED")]);
        assert!(user_approved(&reviews, "alice"));
    }

    #[test]
    fn user_approved_changes_requested_after_approved() {
        // Alice approved then requested changes — approved is overridden
        let reviews = make_reviews(&[("alice", "APPROVED"), ("alice", "CHANGES_REQUESTED")]);
        assert!(!user_approved(&reviews, "alice"));
    }

    #[test]
    fn user_approved_dismissed_after_approved() {
        let reviews = make_reviews(&[("alice", "APPROVED"), ("alice", "DISMISSED")]);
        assert!(!user_approved(&reviews, "alice"));
    }

    #[test]
    fn user_approved_approved_after_changes_requested() {
        // Later approval wins over earlier changes request
        let reviews = make_reviews(&[("alice", "CHANGES_REQUESTED"), ("alice", "APPROVED")]);
        assert!(user_approved(&reviews, "alice"));
    }

    #[test]
    fn user_approved_only_other_user() {
        let reviews = make_reviews(&[("bob", "APPROVED")]);
        assert!(!user_approved(&reviews, "alice"));
    }

    #[test]
    fn user_approved_ignores_other_users() {
        // Only Alice's reviews matter for "alice"; Bob's APPROVED is irrelevant
        let reviews = make_reviews(&[
            ("bob", "APPROVED"),
            ("alice", "COMMENTED"),
            ("carol", "CHANGES_REQUESTED"),
        ]);
        assert!(!user_approved(&reviews, "alice"));
    }

    #[test]
    fn user_approved_pending_is_ignored() {
        let reviews = make_reviews(&[("alice", "PENDING")]);
        assert!(!user_approved(&reviews, "alice"));
    }

    #[test]
    fn user_approved_dismissed_is_ignored_for_other_users() {
        // Dismissed only clears approval for the same user
        let reviews = make_reviews(&[("alice", "DISMISSED"), ("bob", "APPROVED")]);
        assert!(!user_approved(&reviews, "alice"));
        assert!(user_approved(&reviews, "bob"));
    }

    #[test]
    fn trusted_users_approved_no_logins() {
        let reviews = make_reviews(&[("alice", "APPROVED")]);
        assert!(!trusted_users_approved(&reviews, &[]));
    }

    #[test]
    fn trusted_users_approved_any_one_approves() {
        // Either of the trusted users approving is enough; the other's state is irrelevant.
        let reviews = make_reviews(&[("alice", "APPROVED"), ("bob", "CHANGES_REQUESTED")]);
        let trusted = vec!["alice".to_string(), "bob".to_string()];
        assert!(trusted_users_approved(&reviews, &trusted));
    }

    #[test]
    fn trusted_users_approved_changes_requested_after_approved_clears() {
        // A later CHANGES_REQUESTED from the same trusted user clears their approval.
        let reviews = make_reviews(&[
            ("alice", "APPROVED"),
            ("alice", "CHANGES_REQUESTED"),
            ("bob", "APPROVED"),
        ]);
        let trusted = vec!["alice".to_string(), "bob".to_string()];
        assert!(trusted_users_approved(&reviews, &trusted));
    }

    #[test]
    fn trusted_users_approved_all_changed_or_dismissed() {
        let reviews = make_reviews(&[("alice", "CHANGES_REQUESTED"), ("bob", "DISMISSED")]);
        let trusted = vec!["alice".to_string(), "bob".to_string()];
        assert!(!trusted_users_approved(&reviews, &trusted));
    }

    #[test]
    fn trusted_users_approved_ignores_untrusted_reviewers() {
        // An untrusted user approving does not satisfy the predicate.
        let reviews = make_reviews(&[("eve", "APPROVED")]);
        let trusted = vec!["alice".to_string(), "bob".to_string()];
        assert!(!trusted_users_approved(&reviews, &trusted));
    }

    #[test]
    fn pull_request_without_a_stack_parses() {
        let json = r#"{"number":3,"title":"Add feature","draft":false}"#;

        let pr: PullRequest = serde_json::from_str(json).unwrap();

        assert_eq!(pr.number, 3);
        assert!(pr.stack.is_none());
    }

    #[test]
    fn pull_request_in_a_stack_carries_its_stack_number() {
        let json = r#"{"number":3,"title":"Add feature","draft":false,"stack":{"id":1,"number":7,"base":{"ref":"trunk","sha":"abc"},"size":2,"position":1}}"#;

        let pr: PullRequest = serde_json::from_str(json).unwrap();

        assert_eq!(pr.stack.map(|stack| stack.number), Some(7));
    }

    #[test]
    fn stack_layers_are_parsed_bottom_to_top() {
        let json = r#"{"id":1,"number":7,"open":true,"base":{"ref":"trunk","sha":null},"pull_requests":[{"number":2,"state":"closed","draft":false,"merged_at":"2026-12-05T09:03:14Z","user":{"login":"alice"},"base":{"ref":"trunk","sha":null},"head":{"ref":"alice/feature","sha":"aaa"}},{"number":3,"state":"open","draft":true,"merged_at":null,"user":{"login":"bob"},"base":{"ref":"alice/feature","sha":"aaa"},"head":{"ref":"bob/feature","sha":"bbb"}}]}"#;

        let stack: Stack = serde_json::from_str(json).unwrap();

        assert_eq!(stack.number, 7);
        assert_eq!(stack.pull_requests.len(), 2);
        assert_eq!(stack.pull_requests[0].number, 2);
        assert_eq!(stack.pull_requests[0].state, "closed");
        assert_eq!(
            stack.pull_requests[0].merged_at.as_deref(),
            Some("2026-12-05T09:03:14Z")
        );
        assert!(!stack.pull_requests[0].is_open());
        assert!(stack.pull_requests[0].is_merged());
        assert_eq!(stack.pull_requests[1].number, 3);
        assert!(stack.pull_requests[1].draft);
        assert!(stack.pull_requests[1].merged_at.is_none());
        assert_eq!(stack.pull_requests[1].base.branch, "alice/feature");
        assert_eq!(stack.pull_requests[1].head.sha, "bbb");
        assert!(stack.pull_requests[1].is_open());
        assert!(!stack.pull_requests[1].is_merged());
        assert_eq!(
            stack.pull_requests[1]
                .user
                .as_ref()
                .map(|user| user.login.as_str()),
            Some("bob")
        );
    }

    async fn merge_stack_outcome(status: u16, body: serde_json::Value) -> MergeOutcome {
        let server = MockServer::start().await;
        Mock::given(method("PUT"))
            .and(path("/repos/octo/demo/pulls/2/merge-async"))
            .respond_with(ResponseTemplate::new(status).set_body_json(body))
            .mount(&server)
            .await;

        let client =
            GitHubClient::with_base_url(&server.uri(), "token", MergeMethod::Squash).unwrap();
        let repo = Repo {
            owner: "octo".to_string(),
            name: "demo".to_string(),
        };

        client.merge_stack(&repo, 2).await.unwrap()
    }

    #[tokio::test]
    async fn merge_stack_reports_what_github_answered() {
        let cases = [
            (409, json!({ "status": "pending" }), MergeOutcome::InFlight),
            (
                400,
                json!({ "status": "failed", "details": { "message": "Pull request is closed." } }),
                MergeOutcome::Refused("Pull request is closed.".to_string()),
            ),
            (202, json!({ "status": "pending" }), MergeOutcome::Pending),
            (200, json!({ "status": "merged" }), MergeOutcome::Merged),
            (
                200,
                json!({ "status": "failed", "details": { "message": "Base branch was modified." } }),
                MergeOutcome::Refused("Base branch was modified.".to_string()),
            ),
        ];

        for (status, body, expected) in cases {
            assert_eq!(merge_stack_outcome(status, body).await, expected);
        }
    }

    #[tokio::test]
    async fn commits_behind_escapes_a_branch_name_that_looks_like_a_url() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/repos/octo/demo/compare/feature%231...head-sha"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({ "behind_by": 2 })))
            .mount(&server)
            .await;

        let client =
            GitHubClient::with_base_url(&server.uri(), "token", MergeMethod::Squash).unwrap();
        let repo = Repo {
            owner: "octo".to_string(),
            name: "demo".to_string(),
        };

        assert_eq!(
            client
                .commits_behind(&repo, "feature#1", "head-sha")
                .await
                .unwrap(),
            2
        );
    }
}
