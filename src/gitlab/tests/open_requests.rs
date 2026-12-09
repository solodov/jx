use super::*;
use crate::repository::RuntimeEnvironment;
use serde_json::{json, Value};

#[test]
fn open_request_query_excludes_drafts_and_paginates_without_per_request_calls() {
    let environment = RuntimeEnvironment::new(
        "/workspace",
        [("JX_GITLAB_TOKEN".to_owned(), "placeholder".to_owned())],
    );
    let client = GitLabClient::from_environment(&environment).unwrap();
    let request = client
        .open_request_query("group/subgroup/project", Some("opaque="))
        .build()
        .unwrap();
    assert_eq!(request.method(), Method::POST);
    assert_eq!(request.url().as_str(), "https://gitlab.com/api/graphql");
    assert!(request.headers()["private-token"].is_sensitive());
    let json: Value = serde_json::from_slice(request.body().unwrap().as_bytes().unwrap()).unwrap();
    assert_eq!(
        json["variables"],
        json!({"project": "group/subgroup/project", "cursor": "opaque="})
    );
    assert_eq!(json["query"], OPEN_REQUEST_QUERY);
    assert!(OPEN_REQUEST_QUERY
        .contains("mergeRequests(state: opened, draft: false, first: 100, after: $cursor)"));
    assert!(OPEN_REQUEST_QUERY.contains("createdAt"));
    assert!(OPEN_REQUEST_QUERY.contains("headPipeline { status }"));
    assert!(OPEN_REQUEST_QUERY.contains("approved approvalsRequired"));
    assert!(OPEN_REQUEST_QUERY.contains("reviewers(first: 20)"));
    assert!(OPEN_REQUEST_QUERY.contains("approvedBy(first: 20)"));
}

#[test]
fn open_requests_fetch_each_page_once_and_deduplicate_iids() {
    let mut fetched = Vec::new();
    let requests = pollster::block_on(collect_open_request_pages(async |page, cursor| {
        fetched.push((page, cursor.map(str::to_owned)));
        Ok(match page {
            1 => page_response(&["42", "43"], true, Some("next")),
            2 => page_response(&["43", "44"], false, None),
            _ => panic!("unexpected third page"),
        })
    }))
    .unwrap();

    assert_eq!(fetched, [(1, None), (2, Some("next".to_owned()))]);
    assert_eq!(
        requests.iter().map(|mr| mr.iid).collect::<Vec<_>>(),
        [42, 43, 44]
    );
    let first = &requests[0];
    assert_eq!(first.author.as_ref().unwrap().username, "alice");
    assert_eq!(
        first.author.as_ref().unwrap().name.as_deref(),
        Some("Alice Reviewer")
    );
    assert_eq!(first.head_pipeline.as_ref().unwrap().status, "SUCCESS");
    assert_eq!(first.approved, Some(true));
    assert_eq!(first.created_at.as_deref(), Some("2026-12-01T00:00:00Z"));
}

#[test]
fn open_requests_reject_missing_or_repeated_next_cursors() {
    let err = pollster::block_on(collect_open_request_pages(async |_, _| {
        Ok(page_response(&[], true, None))
    }));
    assert!(matches!(
        err,
        Err(GitLabError::OpenRequestPagination(
            "missing next page cursor"
        ))
    ));

    let mut fetched = 0;
    let err = pollster::block_on(collect_open_request_pages(async |_, _| {
        fetched += 1;
        Ok(page_response(&["42"], true, Some("repeated")))
    }));
    assert_eq!(fetched, 2);
    assert!(matches!(
        err,
        Err(GitLabError::OpenRequestPagination(
            "repeated next page cursor"
        ))
    ));
}

#[test]
fn open_requests_report_graphql_errors_even_when_http_returned_data() {
    let response: OpenRequestResponse = serde_json::from_value(json!({
        "data": {"project": null},
        "errors": [{"message": "project access failed"}]
    }))
    .unwrap();
    assert!(
        matches!(response.into_page(), Err(GitLabError::OpenRequestGraphQl { message }) if message == "project access failed")
    );
}

fn page_response(
    iids: &[&str],
    has_next_page: bool,
    end_cursor: Option<&str>,
) -> GitLabOpenRequestPage {
    let nodes = iids.iter().map(|iid| json!({
        "iid": iid, "title": "Example", "sourceBranch": "topic", "targetBranch": "main",
        "draft": false, "sourceProject": {"fullPath": "group/project"}, "author": {"username": "alice", "name": "Alice Reviewer"},
        "headPipeline": {"status": "SUCCESS"}, "approved": true, "approvalsRequired": 1,
        "detailedMergeStatus": "MERGEABLE", "createdAt": "2026-12-01T00:00:00Z"
    })).collect::<Vec<_>>();
    let response: OpenRequestResponse = serde_json::from_value(json!({
        "data": {"project": {"mergeRequests": {
            "nodes": nodes,
            "pageInfo": {"hasNextPage": has_next_page, "endCursor": end_cursor}
        }}}
    }))
    .unwrap();
    response.into_page().unwrap()
}
