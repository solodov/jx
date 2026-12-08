use super::*;
use crate::gitlab::test_support::{incoming_mr, Server, HOST, PROJECT, SLUG, VIEWER};
use serde_json::json;

#[test]
fn paginates_incoming_queues_and_deduplicates_by_target_project_and_iid() {
    let first_page: Vec<_> = (1..=100)
        .map(|iid| incoming_mr(PROJECT, SLUG, iid, false))
        .collect();
    let shared = incoming_mr(PROJECT, SLUG, 101, true);
    let other_project = "platform/backend/worker";
    let server = Server::json(vec![
        json!(first_page),
        json!([shared]),
        json!([shared, incoming_mr(7, other_project, 101, false)]),
    ]);
    let client = GitLabClient::for_test(server.address);
    let rows = client.incoming_reviews(HOST, VIEWER).unwrap();

    assert_eq!(rows.len(), 102);
    assert!(rows[0].assigned && !rows[0].review_requested);
    let same_iid = rows.iter().filter(|row| row.iid == 101).collect::<Vec<_>>();
    assert_eq!(same_iid.len(), 2);
    assert!(same_iid[0].assigned && same_iid[0].review_requested);
    assert_eq!(same_iid[0].draft, Some(true));
    assert_eq!(same_iid[0].author, "alex");
    assert_eq!(
        same_iid[0].web_url,
        format!("https://{HOST}/{SLUG}/-/merge_requests/101")
    );
    assert_eq!(same_iid[1].project, other_project);
    assert!(!same_iid[1].assigned && same_iid[1].review_requested);

    let requests = server.finish();
    assert!(requests
        .iter()
        .all(|request| request.starts_with("GET /api/v4/merge_requests?")
            && request.contains("state=opened")
            && request.contains("scope=all")));
    assert!(requests[0].contains("assignee_id=17") && requests[0].contains("&page=1"));
    assert!(requests[1].contains("assignee_id=17") && requests[1].contains("&page=2"));
    assert!(requests[2].contains("reviewer_id=17") && !requests[2].contains("assignee_id="));
}

#[test]
fn rejects_links_from_other_instances_without_echoing_them() {
    let mut foreign = incoming_mr(PROJECT, SLUG, 9, false);
    foreign["web_url"] = json!("https://elsewhere.test/platform/backend/api/-/merge_requests/9");
    let server = Server::json(vec![json!([foreign])]);
    let client = GitLabClient::for_test(server.address);
    let error = client
        .incoming_reviews(HOST, VIEWER)
        .unwrap_err()
        .to_string();
    assert!(error.contains("invalid merge request identity or link"));
    assert!(!error.contains("elsewhere.test"));
    assert_eq!(server.finish().len(), 1);
}
