use anyhow::Result;
use tracing::{debug, info, warn};

use crate::config::Repo;
use crate::dependabot;
use crate::github::{trusted_users_approved, GitHubClient, MergeOutcome, PullRequest};

/// Run a single watchdog pass over all configured repositories.
///
/// For every open pull request that is either created by a trusted login
/// (the authenticated user or anyone in `TRUSTED_USERS`) or approved by a
/// trusted login:
/// - if it is behind its base branch, update it via the GitHub API (no clone);
/// - if it is ready to merge, merge it.
///
/// Conflicting Dependabot pull requests are handled separately, whatever their
/// author's trust: Dependabot is asked to resolve the conflict itself.
pub async fn run_pass(
    client: &GitHubClient,
    repos: &[Repo],
    me: &str,
    trusted_logins: &[String],
) -> Result<()> {
    for repo in repos {
        if let Err(err) = process_repo(client, repo, me, trusted_logins).await {
            warn!(repo = %repo, error = %err, "failed to process repository");
        }
    }
    Ok(())
}

async fn process_repo(
    client: &GitHubClient,
    repo: &Repo,
    me: &str,
    trusted_logins: &[String],
) -> Result<()> {
    let prs = client.list_open_pull_requests(repo).await?;
    info!(repo = %repo, count = prs.len(), "checking open pull requests");

    let (stack_numbers, standalone) = split_stacks(&prs);

    for stack_number in stack_numbers {
        if let Err(err) = process_stack(client, repo, stack_number, trusted_logins).await {
            warn!(repo = %repo, stack = stack_number, error = %err, "failed to process stack");
        }
    }

    for pr in standalone {
        if pr.draft {
            continue;
        }
        if let Err(err) = process_pull_request(client, repo, pr, me, trusted_logins).await {
            warn!(repo = %repo, pr = pr.number, error = %err, "failed to process pull request");
        }
    }
    Ok(())
}

/// Split the listed pull requests into the native stacks they belong to and the
/// pull requests that stand alone. A stack is read once, from its own API, and
/// its members never take the standalone path.
fn split_stacks(prs: &[PullRequest]) -> (Vec<u64>, Vec<&PullRequest>) {
    let mut stack_numbers = Vec::new();
    let mut standalone = Vec::new();
    for pr in prs {
        match &pr.stack {
            Some(stack) => {
                if !stack_numbers.contains(&stack.number) {
                    stack_numbers.push(stack.number);
                }
            }
            None => standalone.push(pr),
        }
    }
    (stack_numbers, standalone)
}

/// A native stack and its layers, bottom to top.
struct DiscoveredStack {
    number: u64,
    layers: Vec<DiscoveredLayer>,
}

/// One layer of a native stack.
struct DiscoveredLayer {
    number: u64,
    open: bool,
    merged: bool,
    draft: bool,
    /// The trust decision for the layer. A closed layer is never judged.
    trusted: Option<bool>,
    /// The branch this layer is based on.
    base_branch: String,
    /// The commit this layer's branch points at.
    head_sha: String,
}

/// Read a native stack: its layers bottom to top, each with the trust decision
/// made for it.
async fn discover_stack(
    client: &GitHubClient,
    repo: &Repo,
    stack_number: u64,
    trusted_logins: &[String],
) -> Result<DiscoveredStack> {
    let stack = client.get_stack(repo, stack_number).await?;
    let mut layers = Vec::with_capacity(stack.pull_requests.len());
    for layer in &stack.pull_requests {
        let open = layer.is_open();
        let trusted = if open {
            let author = layer.user.as_ref().map(|user| user.login.as_str());
            Some(
                trust_reason(client, repo, layer.number, author, trusted_logins)
                    .await?
                    .is_some(),
            )
        } else {
            None
        };
        layers.push(DiscoveredLayer {
            number: layer.number,
            open,
            merged: layer.is_merged(),
            draft: layer.draft,
            trusted,
            base_branch: layer.base.branch.clone(),
            head_sha: layer.head.sha.clone(),
        });
    }
    Ok(DiscoveredStack {
        number: stack.number,
        layers,
    })
}

/// Discover a native stack and report the layers it is made of.
async fn process_stack(
    client: &GitHubClient,
    repo: &Repo,
    stack_number: u64,
    trusted_logins: &[String],
) -> Result<()> {
    let stack = discover_stack(client, repo, stack_number, trusted_logins).await?;
    for layer in &stack.layers {
        info!(
            repo = %repo,
            stack = stack.number,
            layer = layer.number,
            open = layer.open,
            merged = layer.merged,
            draft = layer.draft,
            trusted = layer.trusted,
            "stack layer"
        );
    }

    if let Some(layer) = untrusted_layer(&stack.layers) {
        info!(
            repo = %repo,
            stack = stack.number,
            layer = layer.number,
            "stack has an untrusted layer; skipping"
        );
        return Ok(());
    }

    let run = merge_run(&stack.layers);
    let Some(target) = run.last() else {
        info!(
            repo = %repo,
            stack = stack.number,
            "stack has no layer to merge; skipping"
        );
        return Ok(());
    };

    if update_behind_layer(client, repo, &stack, &run).await? {
        info!(
            repo = %repo,
            stack = stack.number,
            "stack updated; merging on the next pass"
        );
        return Ok(());
    }
    match client.merge_stack(repo, target.number).await? {
        MergeOutcome::Pending => {
            info!(
                repo = %repo,
                stack = stack.number,
                layer = target.number,
                "merging stack"
            );
        }
        MergeOutcome::Merged => {
            info!(
                repo = %repo,
                stack = stack.number,
                layer = target.number,
                "stack is already merged"
            );
        }
        MergeOutcome::InFlight => {
            info!(
                repo = %repo,
                stack = stack.number,
                layer = target.number,
                "merge is already in flight"
            );
        }
        MergeOutcome::Refused(reason) => {
            warn!(
                repo = %repo,
                stack = stack.number,
                layer = target.number,
                reason = %reason,
                "GitHub refused to merge the stack"
            );
        }
    }

    Ok(())
}

/// Update the lowest layer of the run that is behind its base branch. GitHub
/// applies the update in the background, so a stack is updated one layer per
/// pass.
async fn update_behind_layer(
    client: &GitHubClient,
    repo: &Repo,
    stack: &DiscoveredStack,
    run: &[&DiscoveredLayer],
) -> Result<bool> {
    for layer in run {
        let behind = client
            .commits_behind(repo, &layer.base_branch, &layer.head_sha)
            .await?;

        if behind == 0 {
            continue;
        }

        info!(
            repo = %repo,
            stack = stack.number,
            layer = layer.number,
            behind,
            "updating layer branch"
        );
        client.update_branch(repo, layer.number).await?;
        return Ok(true);
    }

    Ok(false)
}

/// The layers a stack is merged as: the open, non-draft layers that start at
/// the lowest layer of the stack that is not merged yet.
fn merge_run(layers: &[DiscoveredLayer]) -> Vec<&DiscoveredLayer> {
    let Some(first) = layers.iter().position(|layer| !layer.merged) else {
        return Vec::new();
    };

    layers[first..]
        .iter()
        .take_while(|layer| layer.open && !layer.draft)
        .collect()
}

/// The first open layer of a stack that is not trusted, if there is one.
fn untrusted_layer(layers: &[DiscoveredLayer]) -> Option<&DiscoveredLayer> {
    layers
        .iter()
        .find(|layer| layer.open && layer.trusted == Some(false))
}

async fn process_pull_request(
    client: &GitHubClient,
    repo: &Repo,
    pr: &PullRequest,
    me: &str,
    trusted_logins: &[String],
) -> Result<()> {
    let number = pr.number;
    let detail = client.get_pull_request(repo, number).await?;
    if detail.draft {
        return Ok(());
    }

    if dependabot::is_dependabot(&detail.user.login) && detail.mergeable_state == "dirty" {
        return resolve_dependabot_conflict(client, repo, number, me).await;
    }

    let author = detail.user.login.as_str();
    let Some(reason) = trust_reason(client, repo, number, Some(author), trusted_logins).await?
    else {
        info!(
            repo = %repo,
            pr = number,
            title = %pr.title,
            author,
            "pull request is not trusted; skipping"
        );
        return Ok(());
    };

    let state = detail.mergeable_state.as_str();

    // A PR that is behind its base branch needs to be updated first.
    if state == "behind" {
        info!(
            repo = %repo,
            pr = number,
            title = %pr.title,
            "branch is behind base; updating via GitHub API"
        );
        client.update_branch(repo, number).await?;
        debug!(repo = %repo, pr = number, "branch updated successfully");
        return Ok(());
    }

    // Only attempt to merge when GitHub reports the branch as clean & mergeable.
    let ready = detail.mergeable == Some(true) && state == "clean";
    if !ready {
        info!(
            repo = %repo,
            pr = number,
            mergeable = ?detail.mergeable,
            state,
            "not ready to merge; skipping"
        );
        return Ok(());
    }

    info!(
        repo = %repo,
        pr = number,
        title = %pr.title,
        author,
        reason,
        "merging pull request"
    );
    client.merge_pull_request(repo, number).await?;
    debug!(repo = %repo, pr = number, "pull request merged successfully");

    Ok(())
}

/// Why a pull request is trusted, or `None` when it is not: it was created by a
/// trusted login, or approved by one.
async fn trust_reason(
    client: &GitHubClient,
    repo: &Repo,
    number: u64,
    author: Option<&str>,
    trusted_logins: &[String],
) -> Result<Option<&'static str>> {
    if let Some(login) = author {
        if trusted_logins
            .iter()
            .any(|trusted| trusted.as_str() == login)
        {
            return Ok(Some("created by trusted user"));
        }
    }
    let reviews = client.list_reviews(repo, number).await?;
    Ok(trusted_users_approved(&reviews, trusted_logins).then_some("approved by trusted user"))
}

/// Ask Dependabot to resolve a conflicting pull request: a rebase first, a
/// forced rebase next, then a human.
async fn resolve_dependabot_conflict(
    client: &GitHubClient,
    repo: &Repo,
    number: u64,
    me: &str,
) -> Result<()> {
    let commits = client.list_pull_request_commits(repo, number).await?;
    if dependabot::has_foreign_commits(&commits) {
        warn!(
            repo = %repo,
            pr = number,
            "dependabot pull request conflicts and carries commits dependabot did not \
             author; leaving it to a human, since a forced rebase would drop them"
        );
        return Ok(());
    }

    let comments = client.list_issue_comments(repo, number).await?;
    let previous = dependabot::last_requested_command(
        comments
            .iter()
            .filter(|comment| comment.user.login == me)
            .map(|comment| comment.body.as_str()),
    );

    let Some(command) = dependabot::next_command(previous) else {
        warn!(
            repo = %repo,
            pr = number,
            "dependabot pull request still conflicts after a forced rebase; leaving it to a human"
        );
        return Ok(());
    };

    client
        .create_issue_comment(repo, number, &dependabot::comment_body(command))
        .await?;
    info!(
        repo = %repo,
        pr = number,
        command = command.as_str(),
        "asked dependabot to resolve a merge conflict"
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::github::{MergeMethod, PullRequestStack};

    fn pull_request(number: u64, stack: Option<u64>) -> PullRequest {
        PullRequest {
            number,
            title: format!("pull request {number}"),
            draft: false,
            stack: stack.map(|number| PullRequestStack { number }),
        }
    }

    #[test]
    fn split_stacks_separates_stack_members_from_standalone_pull_requests() {
        let prs = vec![
            pull_request(1, None),
            pull_request(2, Some(7)),
            pull_request(3, Some(7)),
            pull_request(4, None),
        ];

        let (stacks, standalone) = split_stacks(&prs);

        assert_eq!(stacks, vec![7]);
        assert_eq!(
            standalone.iter().map(|pr| pr.number).collect::<Vec<_>>(),
            vec![1, 4]
        );
    }

    #[tokio::test]
    async fn a_pull_request_created_by_a_trusted_login_is_trusted() {
        let client = GitHubClient::new("token", MergeMethod::Merge).unwrap();
        let repo = Repo {
            owner: "octocat".to_string(),
            name: "hello-world".to_string(),
        };

        let reason = trust_reason(&client, &repo, 3, Some("octocat"), &["octocat".to_string()])
            .await
            .unwrap();

        assert_eq!(reason, Some("created by trusted user"));
    }

    fn layer(
        number: u64,
        open: bool,
        merged: bool,
        draft: bool,
        trusted: Option<bool>,
    ) -> DiscoveredLayer {
        DiscoveredLayer {
            number,
            open,
            merged,
            draft,
            trusted,
            base_branch: "main".to_string(),
            head_sha: "0".repeat(40),
        }
    }

    #[test]
    fn merge_run_covers_the_open_layers_above_the_merged_ones() {
        let layers = vec![
            layer(1, false, true, false, None),
            layer(2, true, false, false, Some(true)),
            layer(3, true, false, false, Some(true)),
        ];

        let run = merge_run(&layers);

        assert_eq!(
            run.iter().map(|layer| layer.number).collect::<Vec<_>>(),
            vec![2, 3]
        );
    }

    #[test]
    fn merge_run_stops_at_a_draft_layer() {
        let layers = vec![
            layer(1, true, false, false, Some(true)),
            layer(2, true, false, true, Some(true)),
            layer(3, true, false, false, Some(true)),
        ];

        let run = merge_run(&layers);

        assert_eq!(
            run.iter().map(|layer| layer.number).collect::<Vec<_>>(),
            vec![1]
        );
    }

    #[test]
    fn merge_run_is_empty_when_the_lowest_open_layer_is_a_draft() {
        let layers = vec![
            layer(1, true, false, true, Some(true)),
            layer(2, true, false, false, Some(true)),
        ];

        assert!(merge_run(&layers).is_empty());
    }

    #[test]
    fn untrusted_layer_reports_the_first_open_layer_without_trust() {
        let layers = vec![
            layer(1, false, true, false, None),
            layer(2, true, false, false, Some(false)),
            layer(3, true, false, false, Some(true)),
        ];

        assert_eq!(untrusted_layer(&layers).map(|layer| layer.number), Some(2));
        assert!(untrusted_layer(&[
            layer(1, false, true, false, None),
            layer(2, true, false, false, Some(true))
        ])
        .is_none());
    }
    #[test]
    fn merge_run_is_empty_when_a_layer_was_closed_without_merging() {
        let layers = vec![
            layer(1, false, false, false, None),
            layer(2, true, false, false, Some(true)),
        ];

        assert!(merge_run(&layers).is_empty());
    }

    #[test]
    fn merge_run_stops_at_a_layer_that_was_closed_without_merging() {
        let layers = vec![
            layer(1, true, false, false, Some(true)),
            layer(2, false, false, false, None),
            layer(3, true, false, false, Some(true)),
        ];

        let run = merge_run(&layers);

        assert_eq!(
            run.iter().map(|layer| layer.number).collect::<Vec<_>>(),
            vec![1]
        );
    }
}
