use pr_watchdog::config::Repo;
use pr_watchdog::github::{GitHubClient, MergeMethod};
use wiremock::MockServer;

/// The repository the stub server serves.
pub fn repo() -> Repo {
    Repo {
        owner: "octo".to_string(),
        name: "demo".to_string(),
    }
}

/// A client that talks to the stub server instead of GitHub.
pub fn client(server: &MockServer) -> GitHubClient {
    GitHubClient::with_base_url(&server.uri(), "test-token", MergeMethod::Squash).unwrap()
}

/// The paths the stub server was asked for, in the order it was asked.
pub async fn requested_paths(server: &MockServer) -> Vec<String> {
    server
        .received_requests()
        .await
        .expect("the stub server records every request")
        .iter()
        .map(|request| request.url.path().to_string())
        .collect()
}
