use super::*;
use crate::repository::RuntimeEnvironment;
use futures::{pin_mut, poll};
use serde_json::{json, Value};
use std::cell::{Cell, RefCell};

#[test]
fn open_request_queries_use_cursor_for_ids_and_string_variables_for_details() {
    let environment = RuntimeEnvironment::new(
        "/workspace",
        [("JX_GITLAB_TOKEN".to_owned(), "placeholder".to_owned())],
    );
    let client = GitLabClient::from_environment(&environment).unwrap();
    let project = "group/subgroup/project";
    for (request, query, variables) in [
        (
            client.open_request_query(
                OPEN_REQUEST_IDS_QUERY,
                ListVariables {
                    project,
                    cursor: Some("opaque="),
                },
            ),
            OPEN_REQUEST_IDS_QUERY,
            json!({"project": project, "cursor": "opaque="}),
        ),
        (
            client.open_request_query(
                OPEN_REQUEST_DETAILS_QUERY,
                DetailVariables {
                    project,
                    iids: vec!["42".to_owned()],
                },
            ),
            OPEN_REQUEST_DETAILS_QUERY,
            json!({"project": project, "iids": ["42"]}),
        ),
    ] {
        let request = request.build().unwrap();
        assert_eq!(request.method(), Method::POST);
        assert_eq!(request.url().as_str(), "https://gitlab.com/api/graphql");
        assert!(request.headers()["private-token"].is_sensitive());
        let body: Value =
            serde_json::from_slice(request.body().unwrap().as_bytes().unwrap()).unwrap();
        assert_eq!(body, json!({"query": query, "variables": variables}));
    }
    assert!(
        OPEN_REQUEST_IDS_QUERY.contains("state: opened, draft: false, first: 100, after: $cursor")
    );
    assert!(OPEN_REQUEST_IDS_QUERY.contains("nodes { iid }"));
    assert!(OPEN_REQUEST_DETAILS_QUERY.contains(&format!(
        "state: all, iids: $iids, first: {OPEN_REQUEST_DETAIL_BATCH_SIZE}"
    )));
    for field in [
        "createdAt",
        "headPipeline { status }",
        "approved approvalsRequired detailedMergeStatus",
        "reviewers(first: 20)",
        "approvedBy(first: 20)",
    ] {
        assert!(OPEN_REQUEST_DETAILS_QUERY.contains(field));
    }
}

#[test]
fn open_requests_deduplicate_ids_and_preserve_listing_order_after_out_of_order_completion() {
    let fetched = RefCell::new(Vec::new());
    let finished = RefCell::new(Vec::new());
    let (send, recv) = futures::channel::oneshot::channel::<()>();
    let release = RefCell::new(Some(send));
    let slow = RefCell::new(Some(recv));
    let requests = pollster::block_on(collect_open_requests(
        async |page, cursor| {
            fetched.borrow_mut().push((page, cursor.map(str::to_owned)));
            Ok(match page {
                1 => id_page(&[42, 43], true, Some("next")),
                2 => id_page(&[43], true, Some("third")),
                3 => id_page(&[43, 44], false, None),
                _ => panic!("unexpected page {page}"),
            })
        },
        async |page, ids| {
            match page {
                1 => {
                    assert_eq!(ids, [42, 43]);
                    let wait = slow.borrow_mut().take().unwrap();
                    wait.await.unwrap();
                }
                3 => {
                    assert_eq!(ids, [44]);
                    release.borrow_mut().take().unwrap().send(()).unwrap();
                }
                _ => panic!("unexpected batch {page}"),
            }
            finished.borrow_mut().push(page);
            checked_open_requests(
                detail_page(
                    &ids.iter()
                        .rev()
                        .map(|&iid| (iid, "opened", false))
                        .collect::<Vec<_>>(),
                    false,
                ),
                ids,
                OpenRequestDetailCoverage::Exact,
            )
        },
    ))
    .unwrap();

    assert_eq!(
        *fetched.borrow(),
        [
            (1, None),
            (2, Some("next".to_owned())),
            (3, Some("third".to_owned()))
        ]
    );
    assert_eq!(*finished.borrow(), [3, 1]);
    assert_eq!(
        requests.iter().map(|mr| mr.iid).collect::<Vec<_>>(),
        [42, 43, 44]
    );
    let first = &requests[0];
    assert_eq!(
        first.author.as_ref().unwrap().name.as_deref(),
        Some("Alice Reviewer")
    );
    assert_eq!(first.head_pipeline.as_ref().unwrap().status, "success");
    assert_eq!(first.approved, Some(true));
    assert_eq!(first.created_at.as_deref(), Some("2026-12-01T00:00:00Z"));
}

#[test]
fn listing_overlaps_details_with_one_page_of_read_ahead() {
    let listed = Cell::new(0);
    let fetching = Cell::new(0);
    pollster::block_on(async {
        let load = collect_open_requests(
            async |page, _| {
                if page == 2 {
                    future::poll_fn(|_| {
                        if fetching.get() == 0 {
                            std::task::Poll::Pending
                        } else {
                            std::task::Poll::Ready(())
                        }
                    })
                    .await;
                }
                listed.set(page);
                Ok(id_page(&[page as u64], true, Some(&page.to_string())))
            },
            async |_, _| {
                fetching.set(fetching.get() + 1);
                future::pending().await
            },
        );
        pin_mut!(load);
        assert!(poll!(&mut load).is_pending());
        assert_eq!(listed.get(), 1);
        assert_eq!(fetching.get(), 1);
        for _ in 0..DETAIL_BATCH_CONCURRENCY + 1 {
            assert!(poll!(&mut load).is_pending());
        }
        assert_eq!(listed.get(), DETAIL_BATCH_CONCURRENCY + 1);
        assert_eq!(fetching.get(), DETAIL_BATCH_CONCURRENCY);
    });
}

#[test]
fn empty_listing_does_not_fetch_details() {
    let requests = pollster::block_on(collect_open_requests(
        async |_, _| Ok(id_page(&[], false, None)),
        async |_, _| panic!("empty page requested details"),
    ))
    .unwrap();
    assert!(requests.is_empty());
}

#[test]
fn open_requests_reject_missing_or_repeated_next_cursors() {
    for (cursor, expected) in [
        (None, "missing next page cursor"),
        (Some("repeat"), "repeated next page cursor"),
    ] {
        let listed = Cell::new(0);
        let err = pollster::block_on(collect_open_requests(
            async |page, _| {
                listed.set(page);
                Ok(id_page(&[], true, cursor))
            },
            async |_, _| panic!("empty page requested details"),
        ));
        assert!(
            matches!(err, Err(GitLabError::OpenRequestPagination(message)) if message == expected)
        );
        assert_eq!(listed.get(), if cursor.is_some() { 2 } else { 1 });
    }
}

#[test]
fn detail_batches_omit_requests_closed_or_drafted_during_loading() {
    let batch = detail_page(
        &[
            (42, "closed", false),
            (43, "opened", true),
            (44, "opened", false),
        ],
        false,
    );
    let requests =
        checked_open_requests(batch, &[42, 43, 44], OpenRequestDetailCoverage::Exact).unwrap();
    assert_eq!(requests.iter().map(|mr| mr.iid).collect::<Vec<_>>(), [44]);
}

#[test]
fn personal_details_require_complete_reviewer_facts() {
    for truncated in [false, true] {
        let detail: OpenRequestDetail = serde_json::from_value(json!({
            "iid": "42", "title": "Draft", "sourceBranch": "topic", "targetBranch": "main",
            "draft": true, "state": "opened", "sourceProject": {"fullPath": "group/project"},
            "approved": false, "approvalsRequired": 2, "approvalsLeft": 1, "diffHeadSha": "abcd",
            "reviewers": {"nodes": [], "pageInfo": {"hasNextPage": truncated}},
            "approvedBy": {"nodes": [], "pageInfo": {"hasNextPage": false}}
        }))
        .unwrap();
        let result = detail.into_personal("group/project");
        if truncated {
            assert!(matches!(result, Err(GitLabError::OpenRequestPagination(_))));
        } else {
            let facts = result.unwrap();
            assert_eq!(facts.sha.as_deref(), Some("abcd"));
            assert_eq!(facts.approvals.unwrap().approvals_left, Some(1));
        }
    }
}

#[test]
fn personal_details_keep_a_failed_merge_train_pipeline_on_a_mergeable_request() {
    let detail: OpenRequestDetail = serde_json::from_value(json!({
        "iid": "42", "title": "Example", "sourceBranch": "topic", "targetBranch": "main",
        "draft": false, "state": "opened", "sourceProject": {"fullPath": "group/project"},
        "diffHeadSha": "source-head",
        "headPipeline": {
            "status": "FAILED", "ref": "refs/merge-requests/42/train", "sha": "train-head"
        },
        "detailedMergeStatus": "MERGEABLE",
        "approved": true, "approvalsRequired": 1, "approvalsLeft": 0,
        "reviewers": {"nodes": [], "pageInfo": {"hasNextPage": false}},
        "approvedBy": {"nodes": [], "pageInfo": {"hasNextPage": false}}
    }))
    .unwrap();

    let facts = detail.into_personal("group/project").unwrap();

    assert_eq!(facts.pipeline_status.as_deref(), Some("failed"));
    assert_eq!(facts.merge_status.as_deref(), Some("mergeable"));
    assert_eq!(facts.sha.as_deref(), Some("source-head"));
}

#[test]
fn detail_batches_reject_missing_unexpected_duplicate_or_paginated_ids() {
    for (ids, has_next_page) in [
        (vec![42, 44], false),
        (vec![42, 42], false),
        (vec![42, 43], true),
    ] {
        let nodes = ids
            .into_iter()
            .map(|iid| (iid, "opened", false))
            .collect::<Vec<_>>();
        for coverage in [
            OpenRequestDetailCoverage::Exact,
            OpenRequestDetailCoverage::Available,
        ] {
            let result =
                checked_open_requests(detail_page(&nodes, has_next_page), &[42, 43], coverage);
            assert!(matches!(result, Err(GitLabError::OpenRequestPagination(_))));
        }
    }
}

#[test]
fn only_available_coverage_allows_an_iid_to_disappear() {
    let nodes = [
        (44, "opened", false),
        (43, "closed", false),
        (42, "opened", false),
    ];
    let ids = [42, 43, 44, 45];
    let strict = checked_open_requests(
        detail_page(&nodes, false),
        &ids,
        OpenRequestDetailCoverage::Exact,
    );
    assert!(matches!(strict, Err(GitLabError::OpenRequestPagination(_))));
    let available = checked_open_requests(
        detail_page(&nodes, false),
        &ids,
        OpenRequestDetailCoverage::Available,
    )
    .unwrap();
    assert_eq!(
        available.iter().map(|mr| mr.iid).collect::<Vec<_>>(),
        [42, 44]
    );
}

#[test]
fn failed_detail_batch_does_not_return_partial_results() {
    let result = pollster::block_on(collect_open_requests(
        async |page, _| Ok(id_page(&[page as u64], page == 1, Some("next"))),
        async |page, ids| {
            if page == 2 {
                return Err(GitLabError::OpenRequestPagination("broken batch"));
            }
            checked_open_requests(
                detail_page(&[(ids[0], "opened", false)], false),
                ids,
                OpenRequestDetailCoverage::Exact,
            )
        },
    ));
    assert!(matches!(
        result,
        Err(GitLabError::OpenRequestPagination("broken batch"))
    ));
}

#[test]
fn open_requests_report_graphql_errors_even_when_http_returned_data() {
    let response: OpenRequestResponse<OpenRequestId> = serde_json::from_value(json!({
        "data": {"project": null},
        "errors": [{"message": "project access failed"}]
    }))
    .unwrap();
    assert!(
        matches!(response.into_page(), Err(GitLabError::OpenRequestGraphQl { message }) if message == "project access failed")
    );
}

fn id_page(ids: &[u64], has_next_page: bool, end_cursor: Option<&str>) -> OpenRequestIdPage {
    parse_page(
        ids.iter()
            .map(|iid| json!({"iid": iid.to_string()}))
            .collect(),
        has_next_page,
        end_cursor,
    )
}

fn detail_page(
    rows: &[(u64, &str, bool)],
    has_next_page: bool,
) -> OpenRequestPage<OpenRequestDetail> {
    let nodes = rows.iter().map(|(iid, state, draft)| json!({
        "iid": iid.to_string(), "title": "Example", "sourceBranch": "topic", "targetBranch": "main",
        "draft": draft, "state": state, "sourceProject": {"fullPath": "group/project"}, "author": {"username": "alice", "name": "Alice Reviewer"},
        "headPipeline": {"status": "SUCCESS"}, "approved": true, "approvalsRequired": 1,
        "detailedMergeStatus": "MERGEABLE", "createdAt": "2026-12-01T00:00:00Z"
    })).collect();
    parse_page(nodes, has_next_page, None)
}

fn parse_page<T: DeserializeOwned>(
    nodes: Vec<Value>,
    has_next_page: bool,
    end_cursor: Option<&str>,
) -> OpenRequestPage<T> {
    let response: OpenRequestResponse<T> = serde_json::from_value(json!({
        "data": {"project": {"mergeRequests": {
            "nodes": nodes,
            "pageInfo": {"hasNextPage": has_next_page, "endCursor": end_cursor}
        }}}
    }))
    .unwrap();
    response.into_page().unwrap()
}
