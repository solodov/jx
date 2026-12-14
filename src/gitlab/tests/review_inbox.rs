use super::*;
use serde_json::{json, Value};
use std::cell::RefCell;

#[test]
fn incoming_review_candidates_use_the_authenticated_viewers_open_queue() {
    let url = candidate_url(None, 2);
    let parameters = url
        .query_pairs()
        .into_owned()
        .collect::<std::collections::BTreeMap<_, _>>();
    assert_eq!(url.host_str(), Some(API_HOST));
    assert_eq!(url.path(), "/api/v4/merge_requests");
    assert_eq!(parameters["scope"], "reviews_for_me");
    assert_eq!(parameters["state"], "opened");
    assert_eq!(parameters["page"], "2");
}

#[test]
fn unclaimed_candidates_use_a_project_scoped_ready_queue() {
    let url = candidate_url(Some("group/subgroup/project"), 3);
    let parameters = url
        .query_pairs()
        .into_owned()
        .collect::<std::collections::BTreeMap<_, _>>();
    assert_eq!(
        url.path(),
        "/api/v4/projects/group%2Fsubgroup%2Fproject/merge_requests"
    );
    assert_eq!(parameters["scope"], "all");
    assert_eq!(parameters["reviewer_id"], "None");
    assert_eq!(parameters["state"], "opened");
    assert_eq!(parameters["draft"], "false");
    assert_eq!(parameters["page"], "3");
}

#[test]
fn unclaimed_reviews_require_a_live_empty_reviewer_roster() {
    let project = "group/project";
    let viewer = viewer();
    let candidate = candidate(project, 42);
    let repository = candidate.repository().unwrap();
    for (reviewers, author, draft, expected) in [
        (json!({"nodes": []}), "alice", false, true),
        (
            json!({"nodes": [{"username": "other"}]}),
            "alice",
            false,
            false,
        ),
        (
            json!({"nodes": [{"username": "viewer"}]}),
            "alice",
            false,
            false,
        ),
        (Value::Null, "alice", false, false),
        (json!({"nodes": []}), "VIEWER", false, false),
        (json!({"nodes": []}), "alice", true, false),
    ] {
        let mut request = open_request_json(42);
        request["reviewers"] = reviewers;
        request["author"] = json!({"username": author});
        request["draft"] = json!(draft);
        let row = unclaimed_review(
            serde_json::from_value(request).unwrap(),
            &repository,
            &viewer,
            &candidate.author,
        );
        assert_eq!(row.is_some(), expected);
        if let Some(row) = row {
            assert!(row.unclaimed);
            assert!(row.requested_at.is_none());
            assert_eq!(row.status.check_status, PullRequestCheckStatus::Passing);
            assert_eq!(row.status.merge_status, PullRequestMergeStatus::Mergeable);
            assert_eq!(row.status.latest_commit_oid.as_deref(), Some("abcd"));
            assert_eq!(
                row.status.url.as_deref(),
                Some("https://gitlab.com/group/project/-/merge_requests/42")
            );
        }
    }
}

#[test]
fn unclaimed_details_batch_candidates_by_target_project() {
    let first: Vec<_> = (1..=201).map(|iid| candidate("group/first", iid)).collect();
    let projects = [
        ("group/first", first),
        ("group/second", vec![candidate("group/second", 1)]),
        ("group/empty", Vec::new()),
    ];
    let calls = RefCell::new(Vec::new());
    let reviews = pollster::block_on(load_unclaimed_batches(
        &projects,
        &viewer(),
        async |project, ids| {
            calls
                .borrow_mut()
                .push((project.to_owned(), ids[0], ids.len()));
            Ok(ids
                .iter()
                .filter(|iid| **iid != 100)
                .map(|&iid| serde_json::from_value(open_request_json(iid)).unwrap())
                .collect())
        },
    ))
    .unwrap();
    let mut calls = calls.into_inner();
    calls.sort();
    assert_eq!(
        calls,
        [
            ("group/first".to_owned(), 1, 100),
            ("group/first".to_owned(), 101, 100),
            ("group/first".to_owned(), 201, 1),
            ("group/second".to_owned(), 1, 1),
        ]
    );
    assert_eq!(reviews.len(), 201);
    assert!(reviews
        .iter()
        .all(|row| row.unclaimed && row.status.number != 100));
    assert_eq!(
        reviews.iter().filter(|row| row.status.number == 1).count(),
        2
    );
}

#[test]
fn a_live_assignment_wins_when_both_listings_include_the_same_mr() {
    let (viewer, candidate) = (viewer(), candidate("group/project", 42));
    let assignment = ReviewAssignment {
        user: ReviewAssignee { id: viewer.id },
        state: "unreviewed".to_owned(),
        created_at: Some("2026-06-01T00:00:00Z".to_owned()),
    };
    let repository = candidate.repository().unwrap();
    let make_details = || ReviewDetails {
        iid: 42,
        title: "Example".to_owned(),
        source_branch: "topic".to_owned(),
        target_branch: "main".to_owned(),
        draft: false,
        author: candidate.author.clone(),
        created_at: None,
        head_pipeline: None,
        merge_status: None,
        head_oid: None,
    };
    let assigned = make_details()
        .into_review(repository.clone(), &viewer, Some(&assignment))
        .unwrap();
    let unclaimed = make_details()
        .into_review(repository, &viewer, None)
        .unwrap();
    let reviews = combine_reviews(vec![assigned], vec![unclaimed]);
    assert_eq!(reviews.len(), 1);
    assert!(!reviews[0].unclaimed);
    assert_eq!(
        reviews[0].status.review_status,
        PullRequestReviewStatus::ReviewRequested
    );
    assert_eq!(reviews[0].requested_at, assignment.created_at);
}

#[test]
fn keeps_only_the_current_viewers_unreviewed_assignment() {
    let assignments: Vec<ReviewAssignment> = serde_json::from_value(serde_json::json!([
        {"user": {"id": 3}, "state": "unreviewed", "created_at": "2026-06-01T00:00:00Z"},
        {"user": {"id": 4}, "state": "reviewed", "created_at": "2026-06-02T00:00:00Z"},
        {"user": {"id": 5}, "state": "approved"},
        {"user": {"id": 7}, "state": "review_started"}
    ]))
    .unwrap();
    assert_eq!(
        incoming_assignment(&assignments, 3)
            .unwrap()
            .created_at
            .as_deref(),
        Some("2026-06-01T00:00:00Z")
    );
    assert!(incoming_assignment(&assignments, 7).is_some());
    for id in [4, 5, 6] {
        assert!(incoming_assignment(&assignments, id).is_none());
    }
}

#[test]
fn review_identity_uses_the_full_target_project_and_rejects_mismatches() {
    let mut candidate = candidate("group/subgroup/project", 12);
    assert_eq!(candidate.key(), (8, 12));
    assert_eq!(
        candidate.repository().unwrap().slug,
        "group/subgroup/project"
    );
    for url in [
        "https://other.example/group/project/-/merge_requests/12",
        "https://gitlab.com/group/project/-/merge_requests/13",
        "https://gitlab.com/group/../project/-/merge_requests/12",
    ] {
        candidate.web_url = url.to_owned();
        assert!(candidate.repository().is_err(), "{url}");
    }
}

fn viewer() -> GitLabReviewViewer {
    GitLabReviewViewer {
        id: 3,
        username: "viewer".to_owned(),
        name: None,
    }
}

fn candidate(project: &str, iid: u64) -> ReviewCandidate {
    ReviewCandidate {
        project_id: 7,
        target_project_id: Some(8),
        iid,
        web_url: format!("https://gitlab.com/{project}/-/merge_requests/{iid}"),
        author: GitLabUser {
            username: "alice".to_owned(),
            name: None,
        },
    }
}

fn open_request_json(iid: u64) -> Value {
    json!({
        "iid": iid.to_string(), "title": "Example", "sourceBranch": "topic",
        "targetBranch": "main", "draft": false, "headPipeline": {"status": "SUCCESS"},
        "detailedMergeStatus": "MERGEABLE", "diffHeadSha": "abcd", "reviewers": {"nodes": []}
    })
}
