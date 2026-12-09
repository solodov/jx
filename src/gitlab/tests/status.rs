use super::*;
use std::collections::BTreeMap;

#[test]
fn uses_project_scoped_read_endpoints_for_authored_requests_and_approvals() {
    let authored = authored_merge_requests_url("group/subgroup/project", 2);
    assert_eq!(authored.host_str(), Some("gitlab.com"));
    assert_eq!(
        authored.path(),
        "/api/v4/projects/group%2Fsubgroup%2Fproject/merge_requests"
    );
    let query = authored.query_pairs().collect::<BTreeMap<_, _>>();
    assert_eq!(query["scope"], "created_by_me");
    assert_eq!(query["state"], "opened");
    assert_eq!(query["page"], "2");

    let approvals = merge_request_approvals_url("group/subgroup/project", 123);
    assert_eq!(
        approvals.path(),
        "/api/v4/projects/group%2Fsubgroup%2Fproject/merge_requests/123/approvals"
    );
}

#[test]
fn parses_missing_pipeline_and_optional_approval_counts() {
    let request: GitLabMergeRequestStatus = serde_json::from_value(serde_json::json!({
        "iid": 42,
        "title": "Changes",
        "source_branch": "topic",
        "target_branch": "main",
        "source_project_id": 7,
        "target_project_id": 7,
        "state": "opened",
        "draft": true,
        "head_pipeline": null,
        "sha": "latest-head",
        "created_at": "2026-12-01T00:00:00Z",
        "reviewers": [{"username": "alice-login", "name": "Alice Reviewer"}]
    }))
    .unwrap();
    assert!(request.merge_request.draft);
    assert!(request.head_pipeline.is_none());
    assert!(request.detailed_merge_status.is_none());
    assert_eq!(request.sha.as_deref(), Some("latest-head"));
    assert_eq!(request.created_at.as_deref(), Some("2026-12-01T00:00:00Z"));
    assert_eq!(request.reviewers[0].name.as_deref(), Some("Alice Reviewer"));

    let approvals: GitLabApprovals = serde_json::from_value(serde_json::json!({
        "approved": true,
        "approved_by": [{"user": {"username": "pat-login"}}]
    }))
    .unwrap();
    assert_eq!(approvals.approved, Some(true));
    assert!(approvals.approvals_required.is_none());
    assert_eq!(approvals.approved_by[0].user.username, "pat-login");
}
