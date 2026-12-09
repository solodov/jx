use super::*;
use crate::gitlab::GitLabPipeline;
use std::sync::Mutex;

#[test]
fn combines_authored_and_saved_merge_requests_in_stack_order() {
    let project = "group/team/project";
    let project_url = format!("https://gitlab.com/{project}");
    let root = mr(11, "topic/root", "main");
    let child = mr(15, "topic/child", "topic/root");
    let mut foreign = mr(21, "topic/fork", "main");
    foreign.source_project_id = Some(8);
    let cached_elsewhere = pull_request_record(
        "https://gitlab.com/group/other",
        &mr(22, "other/topic", "main"),
    );
    let metadata = upsert_stack_metadata_pull_requests(
        &[pull_request_record(&project_url, &child), cached_elsewhere],
        &StackMetadata::default(),
    );
    let mut child_live = child.clone();
    child_live.draft = true;
    child_live.title = "Current child title".to_owned();
    let api = FakeGitLabStatus {
        authored: vec![root.clone(), foreign],
        statuses: BTreeMap::from([
            (
                11,
                GitLabMergeRequestStatus {
                    merge_request: root,
                    head_pipeline: Some(GitLabPipeline {
                        status: "success".to_owned(),
                    }),
                    detailed_merge_status: Some("mergeable".to_owned()),
                    reviewers: Vec::new(),
                    author: None,
                    sha: Some("latest-head".to_owned()),
                    created_at: Some("2026-12-01T00:00:00Z".to_owned()),
                },
            ),
            (
                15,
                GitLabMergeRequestStatus {
                    merge_request: child_live,
                    head_pipeline: None,
                    detailed_merge_status: Some("draft_status".to_owned()),
                    reviewers: Vec::new(),
                    author: None,
                    sha: None,
                    created_at: None,
                },
            ),
        ]),
        approvals: BTreeMap::from([(
            11,
            GitLabApprovals {
                approved: Some(true),
                approvals_required: Some(1),
                approvals_left: Some(0),
                approved_by: Vec::new(),
            },
        )]),
        ..FakeGitLabStatus::default()
    };

    let report = pollster::block_on(gitlab_stack_status(project, &metadata, &api)).unwrap();

    assert_eq!(api.status_requests.into_inner().unwrap(), [11, 15]);
    assert_eq!(
        report
            .rows
            .iter()
            .map(|row| (row.iid, row.depth))
            .collect::<Vec<_>>(),
        [(11, 0), (15, 1)]
    );
    assert_eq!(report.rows[0].pipeline_status.as_deref(), Some("success"));
    assert_eq!(report.rows[0].head_oid.as_deref(), Some("latest-head"));
    assert_eq!(
        report.rows[0].created_at.as_deref(),
        Some("2026-12-01T00:00:00Z")
    );
    assert_eq!(
        report.rows[0].approvals.as_ref().unwrap().approved,
        Some(true)
    );
    assert_eq!(report.rows[1].title, "Current child title");
    assert_eq!(report.rows[1].target_branch, "topic/root");
    assert_eq!(report.rows[1].lifecycle, "draft");
    assert_eq!(
        report.rows[1].url,
        "https://gitlab.com/group/team/project/-/merge_requests/15"
    );
    assert!(report.rows[1].pipeline_status.is_none());
    assert!(report.rows[1].approvals.is_none());
}

#[test]
fn shows_unknown_for_a_saved_request_that_is_not_visible() {
    let metadata = upsert_stack_metadata_pull_requests(
        &[pull_request_record(
            "https://gitlab.com/group/team/project",
            &mr(42, "topic", "main"),
        )],
        &StackMetadata::default(),
    );
    let api = FakeGitLabStatus::default();

    let report =
        pollster::block_on(gitlab_stack_status("group/team/project", &metadata, &api)).unwrap();

    assert_eq!(api.status_requests.into_inner().unwrap(), [42]);
    assert!(api.approval_requests.into_inner().unwrap().is_empty());
    assert_eq!(report.rows[0].lifecycle, "unknown");
    assert!(report.rows[0].pipeline_status.is_none());
    assert!(report.rows[0].approvals.is_none());
}

fn mr(iid: u64, branch: &str, base: &str) -> GitLabMergeRequest {
    GitLabMergeRequest {
        iid,
        title: format!("Changes on {branch}"),
        description: None,
        target_branch: base.to_owned(),
        source_branch: branch.to_owned(),
        source_project_id: Some(5),
        target_project_id: 5,
        state: "opened".to_owned(),
        draft: false,
        reviewers: Vec::new(),
    }
}

#[derive(Default)]
struct FakeGitLabStatus {
    authored: Vec<GitLabMergeRequest>,
    statuses: BTreeMap<u64, GitLabMergeRequestStatus>,
    approvals: BTreeMap<u64, GitLabApprovals>,
    status_requests: Mutex<Vec<u64>>,
    approval_requests: Mutex<Vec<u64>>,
}

#[async_trait::async_trait]
impl GitLabStackStatusApi for FakeGitLabStatus {
    async fn authored_open_merge_requests(
        &self,
        project: &str,
    ) -> Result<Vec<GitLabMergeRequest>, GitLabError> {
        assert_eq!(project, "group/team/project");
        Ok(self.authored.clone())
    }

    async fn merge_request_status(
        &self,
        project: &str,
        iid: u64,
    ) -> Result<Option<GitLabMergeRequestStatus>, GitLabError> {
        assert_eq!(project, "group/team/project");
        self.status_requests.lock().unwrap().push(iid);
        Ok(self.statuses.get(&iid).cloned())
    }

    async fn merge_request_approvals(
        &self,
        project: &str,
        iid: u64,
    ) -> Result<Option<GitLabApprovals>, GitLabError> {
        assert_eq!(project, "group/team/project");
        self.approval_requests.lock().unwrap().push(iid);
        Ok(self.approvals.get(&iid).cloned())
    }
}
