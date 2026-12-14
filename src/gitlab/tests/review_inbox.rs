use super::*;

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
fn picked_up_requests_are_no_longer_unclaimed_on_refresh() {
    assert!(review_membership(&[], 3, false).is_none());
    assert!(matches!(
        review_membership(&[], 3, true),
        Some(ReviewMembership::Unclaimed)
    ));
    let mut assignments = vec![ReviewAssignment {
        user: ReviewAssignee { id: 4 },
        state: "unreviewed".to_owned(),
        created_at: None,
    }];
    assert!(review_membership(&assignments, 3, true).is_none());
    assignments[0].user.id = 3;
    assert!(matches!(
        review_membership(&assignments, 3, true),
        Some(ReviewMembership::Assigned(_))
    ));
    assignments[0].state = "reviewed".to_owned();
    assert!(review_membership(&assignments, 3, true).is_none());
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
    let mut candidate = ReviewCandidate {
        project_id: 7,
        target_project_id: Some(8),
        iid: 12,
        web_url: "https://gitlab.com/group/subgroup/project/-/merge_requests/12".to_owned(),
        author: GitLabUser {
            username: "alice".to_owned(),
            name: None,
        },
    };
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
