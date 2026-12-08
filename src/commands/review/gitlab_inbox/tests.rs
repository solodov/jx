use super::*;
use crate::gitlab::test_support::{incoming_mr, viewer, Server, HOST, PROJECT, SLUG, VIEWER};
use serde_json::{json, Value};

#[test]
fn json_lists_only_matching_projects_and_marks_unsupported_signals() {
    let mut row = incoming_mr(PROJECT, SLUG, 14, false);
    row.as_object_mut().unwrap().remove("draft");
    row.as_object_mut().unwrap().remove("work_in_progress");
    let server = Server::json(vec![
        viewer(),
        json!([row]),
        json!([row, incoming_mr(6, "ops/tools", 14, true)]),
    ]);
    let filters = review_filter_matchers(&["work:platform/backend/*".to_owned()]).unwrap();
    let client = GitLabClient::for_test(server.address);
    let stdout = load(&target(), ReviewFormat::Json, &filters, &client).unwrap();
    let report: Value = serde_json::from_str(&stdout).unwrap();
    assert_eq!(report["provider"], "gitlab");
    assert_eq!(report["host"], HOST);
    assert_eq!(report["viewer_id"], VIEWER);
    assert_eq!(
        report["unsupported_capabilities"],
        json!(UNSUPPORTED_SIGNALS)
    );
    assert_eq!(
        report["merge_requests"],
        json!([{
            "project_id": PROJECT, "project": SLUG, "iid": 14, "title": "Improve search",
            "author": "alex", "draft": null, "web_url": format!("https://{HOST}/{SLUG}/-/merge_requests/14"),
            "assigned": true, "review_requested": true,
        }])
    );
    let requests = server.finish();
    assert!(requests[0].starts_with("GET /api/v4/user"));
}

#[test]
fn human_list_shows_draft_author_and_link() {
    let mut draft = incoming_mr(PROJECT, SLUG, 9, true);
    draft["title"] = json!("Improve\nsearch\u{1b}");
    let legacy_link = format!("http://{HOST}/{SLUG}/merge_requests/9");
    draft["web_url"] = json!(legacy_link);
    draft.as_object_mut().unwrap().remove("draft"); // Older GitLab versions may only send work_in_progress.
    let server = Server::json(vec![viewer(), json!([draft]), json!([])]);
    let client = GitLabClient::for_test(server.address);
    let stdout = load(&target(), ReviewFormat::Human, &[], &client).unwrap();
    assert!(
        stdout.contains(&format!("{SLUG}!9 [draft]  Improve search  (@alex)")),
        "{stdout}"
    );
    assert!(stdout.contains(&legacy_link), "{stdout}");
    assert!(!stdout.contains('\u{1b}'));
    assert!(stdout.contains("Not supported: CI checks"));
    assert_eq!(server.finish().len(), 3);
}

#[test]
fn reports_a_real_empty_inbox_without_confusing_it_with_api_failure() {
    let empty = Server::json(vec![viewer(), json!([]), json!([])]);
    let client = GitLabClient::for_test(empty.address);
    let stdout = load(&target(), ReviewFormat::Human, &[], &client).unwrap();
    assert!(stdout.contains("No incoming merge requests."));
    assert!(stdout.contains("Not supported: CI checks"));
    assert_eq!(empty.finish().len(), 3);

    let broken = Server::start(vec![
        response(&viewer()),
        response(&json!([incoming_mr(PROJECT, SLUG, 9, false)])),
        "HTTP/1.1 503 Service Unavailable\r\nContent-Length: 7\r\nConnection: close\r\n\r\nprivate"
            .to_owned(),
    ]);
    let client = GitLabClient::for_test(broken.address);
    let error = load(&target(), ReviewFormat::Human, &[], &client)
        .unwrap_err()
        .to_string();
    assert!(
        error.contains("list requested merge request reviews failed") && error.contains("503"),
        "{error}"
    );
    assert!(!error.contains("private"));
    assert_eq!(broken.finish().len(), 3);
}

fn target() -> LayoutSourceConfig {
    LayoutSourceConfig {
        name: "work".to_owned(),
        provider: LayoutProvider::GitLab,
        host: HOST.to_owned(),
        clone_url: crate::repository::CloneUrlFormat::Ssh,
        token_env: None,
    }
}

fn response(value: &Value) -> String {
    let body = value.to_string();
    format!("HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len())
}
