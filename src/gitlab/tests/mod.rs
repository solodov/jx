use super::*;
use std::collections::BTreeMap;

#[test]
fn builds_project_scoped_request_with_sensitive_gitlab_token() {
    let environment = RuntimeEnvironment::new(
        "/workspace",
        [
            (
                "JX_GITHUB_TOKEN".to_owned(),
                "github-placeholder".to_owned(),
            ),
            (
                "JX_GITLAB_TOKEN".to_owned(),
                "gitlab-placeholder".to_owned(),
            ),
        ],
    );
    let client = GitLabClient::from_environment(&environment).expect("GitLab token");
    let request = client
        .request(
            Method::GET,
            open_merge_requests_url("group/team/repo", "topic/fix+one", 2),
        )
        .build()
        .expect("request");
    assert_eq!(request.method(), Method::GET);
    assert_eq!(request.url().scheme(), "https");
    assert_eq!(request.url().host_str(), Some("gitlab.com"));
    assert_eq!(
        request.url().path(),
        "/api/v4/projects/group%2Fteam%2Frepo/merge_requests"
    );

    let query = request.url().query_pairs().collect::<BTreeMap<_, _>>();
    assert_eq!(query["source_branch"], "topic/fix+one");
    assert_eq!(query["scope"], "all");
    assert_eq!(query["state"], "opened");
    assert_eq!(query["page"], "2");
    let token = &request.headers()["private-token"];
    assert!(token.is_sensitive());
    assert_eq!(token.to_str().unwrap(), "gitlab-placeholder");
}

#[test]
fn does_not_use_the_github_token_for_gitlab_requests() {
    let environment = RuntimeEnvironment::new(
        "/workspace",
        [(
            "JX_GITHUB_TOKEN".to_owned(),
            "github-placeholder".to_owned(),
        )],
    );
    assert!(matches!(
        GitLabClient::from_environment(&environment),
        Err(GitLabError::MissingToken)
    ));
}

#[test]
fn metadata_updates_do_not_accidentally_mark_a_draft_ready() {
    let mut request: GitLabMergeRequest = serde_json::from_value(serde_json::json!({
        "iid": 123,
        "title": "Draft: Old title",
        "description": null,
        "source_branch": "topic",
        "target_branch": "main",
        "source_project_id": 19,
        "target_project_id": 19,
        "state": "opened",
        "draft": true
    }))
    .unwrap();

    let update = request.metadata_update(Some("New title"), Some(""), Some("main"));
    assert_eq!(update.title.as_deref(), Some("Draft: New title"));

    request.draft = false;
    request.title = "New title".to_owned();
    let update = request.metadata_update(Some("Draft: New title"), Some(""), Some("main"));
    assert_eq!(update, GitLabMergeRequestUpdate::default());
}

#[test]
fn gitlab_titles_encode_readiness_without_duplicate_draft_markers() {
    assert_eq!(merge_request_title("Fix", true), "Draft: Fix");
    assert_eq!(merge_request_title("Fix", false), "Fix");
    for title in ["[Draft] Fix", "(DRAFT) Fix", "Draft: Fix", "wip: Fix"] {
        assert_eq!(merge_request_title(title, true), title);
        assert_eq!(merge_request_title(title, false), "Fix");
    }
    assert_eq!(merge_request_title("Draft: [WIP] Fix", false), "Fix");
    assert_eq!(merge_request_title("Draƒt: Fix", false), "Draƒt: Fix");
}

#[test]
fn publishing_sends_reviewer_ids_only_when_assignments_change() {
    let existing: GitLabMergeRequest = serde_json::from_value(serde_json::json!({
        "iid": 123,
        "title": "Fix",
        "description": null,
        "source_branch": "topic",
        "target_branch": "main",
        "source_project_id": 19,
        "target_project_id": 19,
        "state": "opened",
        "reviewers": [{"id": 7, "username": "bob"}, {"id": 3, "username": "alice"}]
    }))
    .unwrap();
    let mut create = GitLabMergeRequestCreate {
        source_branch: "topic".to_owned(),
        target_branch: "main".to_owned(),
        title: "Fix".to_owned(),
        description: String::new(),
        remove_source_branch: false,
        reviewer_ids: None,
    };

    assert!(serde_json::to_value(&create)
        .unwrap()
        .get("reviewer_ids")
        .is_none());
    assert_eq!(
        existing.publish_update(&create),
        GitLabMergeRequestUpdate::default()
    );

    create.reviewer_ids = Some(vec![3, 7]);
    assert_eq!(
        existing.publish_update(&create),
        GitLabMergeRequestUpdate::default()
    );

    create.reviewer_ids = Some(vec![3, 9]);
    assert_eq!(
        serde_json::to_value(&create).unwrap()["reviewer_ids"],
        serde_json::json!([3, 9])
    );
    assert_eq!(
        serde_json::to_value(existing.publish_update(&create)).unwrap(),
        serde_json::json!({"reviewer_ids": [3, 9]}),
    );
    assert_eq!(
        existing
            .metadata_update(Some("New title"), Some(""), None)
            .reviewer_ids,
        None,
    );
}

#[test]
fn accepts_only_open_requests_from_the_same_project_and_branch() {
    let mut merge_request: GitLabMergeRequest = serde_json::from_value(serde_json::json!({
        "iid": 123,
        "title": "Fix",
        "description": null,
        "source_branch": "topic/fix",
        "target_branch": "main",
        "source_project_id": 19,
        "target_project_id": 19,
        "state": "opened"
    }))
    .unwrap();

    assert!(matches_bookmark(&merge_request, "topic/fix"));
    assert!(!matches_bookmark(&merge_request, "different"));
    merge_request.source_project_id = Some(40);
    assert!(!matches_bookmark(&merge_request, "topic/fix"));
    merge_request.source_project_id = None;
    assert!(!matches_bookmark(&merge_request, "topic/fix"));
    merge_request.source_project_id = Some(19);
    merge_request.state = "merged".to_owned();
    assert!(!matches_bookmark(&merge_request, "topic/fix"));
}
