mod support;

use pr_watchdog::watcher;
use serde_json::json;
use support::{client, repo, requested_paths};
use wiremock::matchers::{method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

#[tokio::test]
async fn a_pass_reads_a_stack_once_and_judges_every_open_layer() {
    let server = MockServer::start().await;

    Mock::given(method("GET"))
        .and(path("/repos/octo/demo/pulls"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!([
            { "number": 2, "title": "bottom layer", "draft": false, "stack": { "number": 7 } },
            { "number": 3, "title": "top layer", "draft": false, "stack": { "number": 7 } }
        ])))
        .mount(&server)
        .await;

    Mock::given(method("GET"))
        .and(path("/repos/octo/demo/stacks/7"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "number": 7,
            "pull_requests": [
                {
                    "number": 2,
                    "state": "open",
                    "draft": false,
                    "merged_at": null,
                    "user": { "login": "alice" }
                },
                {
                    "number": 3,
                    "state": "open",
                    "draft": false,
                    "merged_at": null,
                    "user": { "login": "bob" }
                }
            ]
        })))
        .mount(&server)
        .await;

    Mock::given(method("GET"))
        .and(path("/repos/octo/demo/pulls/2/reviews"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!([])))
        .mount(&server)
        .await;

    Mock::given(method("GET"))
        .and(path("/repos/octo/demo/pulls/3/reviews"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!([
            { "user": { "login": "octo" }, "state": "APPROVED" }
        ])))
        .mount(&server)
        .await;

    let client = client(&server);
    watcher::run_pass(&client, &[repo()], "octo", &["octo".to_string()])
        .await
        .unwrap();

    assert_eq!(
        requested_paths(&server).await,
        vec![
            "/repos/octo/demo/pulls",
            "/repos/octo/demo/stacks/7",
            "/repos/octo/demo/pulls/2/reviews",
            "/repos/octo/demo/pulls/3/reviews",
        ]
    );
}

#[tokio::test]
async fn a_trusted_stack_is_merged_as_one_group() {
    let server = MockServer::start().await;

    Mock::given(method("GET"))
        .and(path("/repos/octo/demo/pulls"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!([
            { "number": 2, "title": "bottom layer", "draft": false, "stack": { "number": 7 } },
            { "number": 3, "title": "top layer", "draft": false, "stack": { "number": 7 } }
        ])))
        .mount(&server)
        .await;

    Mock::given(method("GET"))
        .and(path("/repos/octo/demo/stacks/7"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "number": 7,
            "pull_requests": [
                {
                    "number": 2,
                    "state": "open",
                    "draft": false,
                    "merged_at": null,
                    "user": { "login": "octo" }
                },
                {
                    "number": 3,
                    "state": "open",
                    "draft": false,
                    "merged_at": null,
                    "user": { "login": "octo" }
                }
            ]
        })))
        .mount(&server)
        .await;

    Mock::given(method("PUT"))
        .and(path("/repos/octo/demo/pulls/3/merge-async"))
        .respond_with(ResponseTemplate::new(202).set_body_json(json!({
            "status": "pending",
            "details": {
                "message": "Merge request enqueued.",
                "uuid": "9f0f6d8c-9a1a-4f0d-8b1a-2f6d3a5c7e11",
                "merge_method": "squash",
                "merge_action": "direct_merge",
                "expected_head_sha": "3f1a0c9e"
            }
        })))
        .mount(&server)
        .await;

    let client = client(&server);
    watcher::run_pass(&client, &[repo()], "octo", &["octo".to_string()])
        .await
        .unwrap();

    assert_eq!(
        requested_paths(&server).await,
        vec![
            "/repos/octo/demo/pulls",
            "/repos/octo/demo/stacks/7",
            "/repos/octo/demo/pulls/3/merge-async",
        ]
    );

    let requests = server.received_requests().await.unwrap();
    let merge = requests.last().unwrap();
    assert_eq!(
        serde_json::from_slice::<serde_json::Value>(&merge.body).unwrap(),
        json!({ "merge_method": "squash" })
    );
}
