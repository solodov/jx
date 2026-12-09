use super::*;
use std::collections::BTreeMap;

#[test]
fn uses_project_scoped_read_endpoints_for_authored_requests_and_approvals() {
    let authored = project_open_merge_requests_url("group/subgroup/project", "created_by_me", 2);
    assert_eq!(authored.host_str(), Some("gitlab.com"));
    assert_eq!(
        authored.path(),
        "/api/v4/projects/group%2Fsubgroup%2Fproject/merge_requests"
    );
    let query = authored.query_pairs().collect::<BTreeMap<_, _>>();
    assert_eq!(query["scope"], "created_by_me");
    assert_eq!(query["state"], "opened");
    assert_eq!(query["page"], "2");
    let survey = project_open_merge_requests_url("group/subgroup/project", "all", 1);
    assert!(survey
        .query_pairs()
        .any(|(key, value)| key == "scope" && value == "all"));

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
        "head_pipeline": null
    }))
    .unwrap();
    assert!(request.merge_request.draft);
    assert!(request.head_pipeline.is_none());
    assert!(request.detailed_merge_status.is_none());

    let approvals: GitLabApprovals =
        serde_json::from_value(serde_json::json!({"approved": true})).unwrap();
    assert_eq!(approvals.approved, Some(true));
    assert!(approvals.approvals_required.is_none());
}
