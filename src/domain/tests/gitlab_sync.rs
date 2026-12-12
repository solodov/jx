use super::*;
use crate::{
    gitlab::{GitLabError, GitLabMergeRequest, GitLabMergeRequestUpdate, GitLabMergeRequests},
    jj::PushedBookmarkSummary,
};
use std::sync::Mutex;

#[test]
fn updates_only_changed_fields_on_existing_merge_requests() {
    let old = bookmark("topic", Some("New title\n\nSame body"), Some("new-base"));
    let no_change = bookmark("untouched", Some("Same title"), None);
    let no_request = bookmark("missing", Some("Ignored"), Some("main"));
    let api = FakeGitLab {
        requests: vec![
            merge_request(1, "topic", "Old title", Some("Same body"), "main"),
            merge_request(2, "untouched", "Same title", None, "main"),
        ],
        ..FakeGitLab::default()
    };

    let report = pollster::block_on(sync_gitlab_merge_requests(
        PROJECT,
        &[&old, &no_change, &no_request],
        &api,
    ));

    assert_eq!(report.updated, [1]);
    assert!(report.error.is_none());
    assert_eq!(
        api.updates.into_inner().unwrap(),
        [(
            "group/project".to_owned(),
            1,
            serde_json::json!({"title": "New title", "target_branch": "new-base"})
        )]
    );
}

#[test]
fn keeps_completed_updates_if_the_api_rejects_a_later_update() {
    let first = bookmark("first", Some("Title"), None);
    let second = bookmark("second", Some("Different title"), None);
    let never_reached = bookmark("third", Some("Not sent"), None);
    let api = FakeGitLab {
        requests: vec![
            merge_request(1, "first", "Title", Some("Remove this body"), "main"),
            merge_request(2, "second", "Old title", None, "main"),
            merge_request(3, "third", "Old title", None, "main"),
        ],
        reject_iid: Some(2),
        ..FakeGitLab::default()
    };

    let report = pollster::block_on(sync_gitlab_merge_requests(
        PROJECT,
        &[&first, &second, &never_reached],
        &api,
    ));

    assert_eq!(report.updated, [1]);
    assert!(report
        .error
        .unwrap()
        .starts_with("second: GitLab.com denied access"));
    assert_eq!(api.lookups.into_inner().unwrap(), ["first", "second"]);
    assert_eq!(
        api.updates.into_inner().unwrap()[0].2,
        serde_json::json!({"description": ""})
    );
}

#[test]
fn reconciles_unchanged_bookmarks_but_excludes_deleted_and_conflicted_ones() {
    let same = bookmark("same", Some("Title"), None);
    let mut deleted = bookmark("deleted", Some("Previous title"), None);
    deleted.new_short_commit_id = None;
    let push = SyncPushOutcome {
        pushed: TrackedPushOutcome {
            pushed_refs: 0,
            bookmarks: vec![
                same.clone(),
                same,
                bookmark("no-metadata", None, None),
                deleted,
                bookmark("conflict", Some("Conflicted"), None),
            ],
            pushed_commits: vec![],
        },
        skipped_conflicted_bookmarks: vec![SkippedPushBookmarkSummary {
            branch: "conflict".to_owned(),
            conflicted_commits: vec![],
        }],
    };

    let bookmarks = gitlab_sync_bookmarks(&push);
    assert_eq!(
        bookmarks
            .iter()
            .map(|bookmark| bookmark.branch.as_str())
            .collect::<Vec<_>>(),
        ["same"]
    );
}

#[test]
fn sync_keeps_the_parent_target_without_adding_stack_context() {
    let parent = merge_request(42, "parent", "Parent", None, "main");
    let child = merge_request(43, "child", "Child", Some("Old prose"), "parent");
    let change = bookmark("child", Some("Child\n\nNew prose"), Some("parent"));
    let api = FakeGitLab {
        requests: vec![parent, child],
        ..Default::default()
    };

    let report = pollster::block_on(sync_gitlab_merge_requests(PROJECT, &[&change], &api));

    assert_eq!(report.updated, [43]);
    assert!(report.error.is_none());
    assert_eq!(api.lookups.into_inner().unwrap(), ["child"]);
    let updates = api.updates.into_inner().unwrap();
    assert_eq!(
        updates[0].2,
        serde_json::json!({"description": "New prose"})
    );
}

#[test]
fn sync_removes_the_old_stack_block_without_replacing_remote_prose() {
    let existing = format!("Remote prose\n\n{STACK_BLOCK}\n\nRemote follow-up");
    for local_description in [None, Some("Child\n\nLocal prose")] {
        let change = bookmark("child", local_description, Some("parent"));
        let api = FakeGitLab {
            requests: vec![merge_request(
                43,
                "child",
                "Child",
                Some(&existing),
                "parent",
            )],
            ..Default::default()
        };

        let report = pollster::block_on(sync_gitlab_merge_requests(PROJECT, &[&change], &api));

        assert_eq!(report.updated, [43]);
        assert!(report.error.is_none());
        assert_eq!(
            api.updates.into_inner().unwrap()[0].2,
            serde_json::json!({"description": "Remote prose\n\nRemote follow-up"})
        );
    }
}

#[test]
fn sync_does_not_restore_an_old_block_from_the_commit_body() {
    let local = format!("Child\n\nLocal prose\n\n{STACK_BLOCK}");
    let change = bookmark("child", Some(&local), Some("parent"));
    let api = FakeGitLab {
        requests: vec![merge_request(
            43,
            "child",
            "Child",
            Some("Local prose"),
            "parent",
        )],
        ..Default::default()
    };

    let report = pollster::block_on(sync_gitlab_merge_requests(PROJECT, &[&change], &api));

    assert!(report.updated.is_empty());
    assert!(report.error.is_none());
    assert!(api.updates.into_inner().unwrap().is_empty());
}

#[test]
fn legacy_cleanup_only_removes_complete_standalone_blocks() {
    let authored = "This mentions `<!-- jx-stack:start -->` inline.";
    let unmatched = "<!-- jx-stack:start -->\nLeave this text alone.";
    let existing = format!("{authored}\n\n{STACK_BLOCK}\n\n{STACK_BLOCK}\n\n{unmatched}");
    assert_eq!(
        pull_request_body_retiring_stack_context(None, Some(&existing)),
        Some(format!("{authored}\n\n{unmatched}"))
    );
    assert_eq!(
        pull_request_body_retiring_stack_context(None, Some(unmatched)),
        None
    );
    assert_eq!(
        pull_request_body_retiring_stack_context(None, Some(STACK_BLOCK)),
        Some(String::new())
    );
}

const PROJECT: &str = "group/project";
const STACK_BLOCK: &str = "<!-- jx-stack:start -->\n### Pull request stack\n\n- [#42](https://gitlab.com/group/project/-/merge_requests/42)\n\n<!-- jx-stack:end -->";

fn bookmark(branch: &str, description: Option<&str>, base: Option<&str>) -> PushedBookmarkSummary {
    PushedBookmarkSummary {
        branch: branch.to_owned(),
        old_short_commit_id: Some("11111111".to_owned()),
        new_short_commit_id: Some("11111111".to_owned()),
        old_short_change_id: None,
        new_short_change_id: None,
        old_description: None,
        new_description: None,
        pull_request_description: description.map(str::to_owned),
        pull_request_base: base.map(str::to_owned),
        new_workspace_visibility: Default::default(),
    }
}

fn merge_request(
    iid: u64,
    branch: &str,
    title: &str,
    body: Option<&str>,
    base: &str,
) -> GitLabMergeRequest {
    GitLabMergeRequest {
        iid,
        title: title.to_owned(),
        description: body.map(str::to_owned),
        target_branch: base.to_owned(),
        source_branch: branch.to_owned(),
        source_project_id: Some(1),
        target_project_id: 1,
        state: "opened".to_owned(),
        draft: false,
        reviewers: Vec::new(),
    }
}

#[derive(Default)]
struct FakeGitLab {
    requests: Vec<GitLabMergeRequest>,
    reject_iid: Option<u64>,
    lookups: Mutex<Vec<String>>,
    updates: Mutex<Vec<(String, u64, serde_json::Value)>>,
}

#[async_trait::async_trait]
impl GitLabMergeRequests for FakeGitLab {
    async fn open_merge_request_for_branch(
        &self,
        project: &str,
        branch: &str,
    ) -> Result<Option<GitLabMergeRequest>, GitLabError> {
        assert_eq!(project, "group/project");
        self.lookups.lock().unwrap().push(branch.to_owned());
        Ok(self
            .requests
            .iter()
            .find(|request| request.source_branch == branch)
            .cloned())
    }

    async fn update_merge_request(
        &self,
        project: &str,
        iid: u64,
        update: &GitLabMergeRequestUpdate,
    ) -> Result<(), GitLabError> {
        if self.reject_iid == Some(iid) {
            return Err(GitLabError::AccessDenied(reqwest::StatusCode::FORBIDDEN));
        }
        self.updates.lock().unwrap().push((
            project.to_owned(),
            iid,
            serde_json::to_value(update).unwrap(),
        ));
        Ok(())
    }
}
