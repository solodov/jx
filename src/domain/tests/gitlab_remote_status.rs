use super::*;
use std::sync::Mutex;

#[test]
fn matching_gitlab_heads_skip_comparison_and_keep_local_commit_count() {
    let api = FakeGitLab::new("cached", 0, 0);
    let report =
        pollster::block_on(gitlab_remote_status_report(&remotes(), workspace(), &api)).unwrap();
    let status = &report.remotes[0];
    assert_eq!(status.comparison.state, StatusState::UpToDate);
    assert!(status.comparison.counts_exact);
    assert_eq!(status.local_ahead_by, 2);
    assert!(api.comparisons.into_inner().unwrap().is_empty());
}

#[test]
fn different_gitlab_heads_compare_both_pinned_shas() {
    for (ahead, behind, state) in [
        (4, 0, StatusState::RemoteAhead),
        (0, 3, StatusState::LocalAhead),
        (4, 3, StatusState::Diverged),
    ] {
        let api = FakeGitLab::new("live", ahead, behind);
        let report =
            pollster::block_on(gitlab_remote_status_report(&remotes(), workspace(), &api)).unwrap();
        let status = &report.remotes[0];
        assert_eq!(
            status.comparison,
            StatusComparison {
                state,
                remote_ahead_by: ahead,
                remote_behind_by: behind,
                counts_exact: true
            }
        );
        assert_eq!(status.repository.slug, "group/team/app");
        assert!(report.fork.is_none());
        let mut comparisons = api.comparisons.into_inner().unwrap();
        comparisons.sort();
        assert_eq!(
            comparisons,
            [
                ("cached".to_owned(), "live".to_owned()),
                ("live".to_owned(), "cached".to_owned())
            ]
        );
    }
}

#[test]
fn different_gitlab_heads_cannot_report_synced_with_empty_ranges() {
    let api = FakeGitLab::new("live", 0, 0);
    let error =
        pollster::block_on(gitlab_remote_status_report(&remotes(), workspace(), &api)).unwrap_err();
    assert!(matches!(
        error,
        GitLabRemoteStatusError::EmptyComparison { .. }
    ));
    assert!(error.to_string().contains("group/team/app"));
}

fn remotes() -> [GitLabStatusRemote; 1] {
    [GitLabStatusRemote {
        name: "origin".to_owned(),
        url: "git@gitlab.com:group/team/app.git".to_owned(),
        repository: RequestRepository {
            host: "gitlab.com".to_owned(),
            slug: "group/team/app".to_owned(),
        },
    }]
}

fn workspace() -> StatusWorkspaceFacts {
    StatusWorkspaceFacts {
        remotes: vec![StatusRemoteFacts {
            remote: "origin".to_owned(),
            branch: "release/v1".to_owned(),
            trunk_git_commit_sha: "cached".to_owned(),
            trunk_short_commit_id: "cached".to_owned(),
            local_ahead_by: 2,
        }],
    }
}

struct FakeGitLab {
    head: &'static str,
    ahead: i64,
    behind: i64,
    comparisons: Mutex<Vec<(String, String)>>,
}

impl FakeGitLab {
    fn new(head: &'static str, ahead: i64, behind: i64) -> Self {
        Self {
            head,
            ahead,
            behind,
            comparisons: Mutex::new(Vec::new()),
        }
    }
}

#[async_trait::async_trait]
impl GitLabRemoteStatusApi for FakeGitLab {
    async fn branch_head(&self, project: &str, branch: &str) -> Result<String, GitLabError> {
        assert_eq!((project, branch), ("group/team/app", "release/v1"));
        Ok(self.head.to_owned())
    }

    async fn count_commits(&self, project: &str, from: &str, to: &str) -> Result<i64, GitLabError> {
        assert_eq!(project, "group/team/app");
        self.comparisons
            .lock()
            .unwrap()
            .push((from.to_owned(), to.to_owned()));
        Ok(if from == "cached" {
            self.ahead
        } else {
            self.behind
        })
    }
}
