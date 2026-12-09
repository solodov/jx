use super::*;
use crate::repository::RuntimeEnvironment;
use serde_json::{json, Value};

#[test]
fn survey_posts_read_query_with_project_and_cursor_variables() {
    let environment = RuntimeEnvironment::new(
        "/workspace",
        [("JX_GITLAB_TOKEN".to_owned(), "placeholder".to_owned())],
    );
    let client = GitLabClient::from_environment(&environment).unwrap();
    let request = client
        .survey_request("group/subgroup/project", Some("opaque="))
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
    assert_eq!(json["query"], SURVEY_QUERY);
    assert!(SURVEY_QUERY.contains("mergeRequests(state: opened, first: 100, after: $cursor)"));
    assert!(SURVEY_QUERY.contains("headPipeline { status }"));
    assert!(SURVEY_QUERY.contains("approved approvalsRequired"));
}

#[test]
fn survey_fetches_each_page_once_and_deduplicates_iids() {
    let mut fetched = Vec::new();
    let requests = pollster::block_on(collect_survey_pages(async |page, cursor| {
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
}

#[test]
fn survey_rejects_missing_or_repeated_next_cursors() {
    let err = pollster::block_on(collect_survey_pages(async |_, _| {
        Ok(page_response(&[], true, None))
    }));
    assert!(matches!(
        err,
        Err(GitLabError::SurveyPagination("missing next page cursor"))
    ));

    let mut fetched = 0;
    let err = pollster::block_on(collect_survey_pages(async |_, _| {
        fetched += 1;
        Ok(page_response(&["42"], true, Some("repeated")))
    }));
    assert_eq!(fetched, 2);
    assert!(matches!(
        err,
        Err(GitLabError::SurveyPagination("repeated next page cursor"))
    ));
}

#[test]
fn survey_reports_graphql_errors_even_when_http_returned_data() {
    let response: SurveyResponse = serde_json::from_value(json!({
        "data": {"project": null},
        "errors": [{"message": "project access failed"}]
    }))
    .unwrap();
    assert!(
        matches!(response.into_page(), Err(GitLabError::SurveyGraphQl { message }) if message == "project access failed")
    );
}

fn page_response(iids: &[&str], has_next_page: bool, end_cursor: Option<&str>) -> GitLabSurveyPage {
    let nodes = iids.iter().map(|iid| json!({
        "iid": iid, "title": "Example", "sourceBranch": "topic", "targetBranch": "main",
        "draft": false, "sourceProject": {"fullPath": "group/project"}, "author": {"username": "alice", "name": "Alice Reviewer"},
        "headPipeline": {"status": "SUCCESS"}, "approved": true, "approvalsRequired": 1,
        "detailedMergeStatus": "MERGEABLE"
    })).collect::<Vec<_>>();
    let response: SurveyResponse = serde_json::from_value(json!({
        "data": {"project": {"mergeRequests": {
            "nodes": nodes,
            "pageInfo": {"hasNextPage": has_next_page, "endCursor": end_cursor}
        }}}
    }))
    .unwrap();
    response.into_page().unwrap()
}
