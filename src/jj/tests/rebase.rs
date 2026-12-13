use super::*;

#[test]
fn advance_trunk_skips_current_change_that_is_not_based_on_current_trunk() {
    // Verifies: sync trunk advancement does not choose PR refs as trunk for protected historical stacks.
    let fixture = TestWorkspace::new("advance-trunk-historical-pr");
    let settings = user_settings().expect("settings");
    let (workspace, repo, main_id) = pollster::block_on(async {
        let (workspace, repo) = Workspace::init_internal_git(
            &settings,
            fixture.path(),
            WorkspaceName::DEFAULT,
            gix::hash::Kind::Sha1,
        )
        .await
        .expect("initialize jj workspace");
        let root = repo.store().root_commit().await;
        let mut tx = repo.start_transaction();
        let stale_pr = write_child_with_files(
            tx.repo_mut(),
            &root,
            "stale landed PR",
            &[("stale.txt", b"stale")],
        )
        .await;
        let historical_base = write_child_with_files(
            tx.repo_mut(),
            &stale_pr,
            "historical trunk base",
            &[("base.txt", b"base")],
        )
        .await;
        let current = write_child_with_files(
            tx.repo_mut(),
            &historical_base,
            "protected PR head",
            &[("current.txt", b"current")],
        )
        .await;
        let main = write_child_with_files(
            tx.repo_mut(),
            &historical_base,
            "current main trunk",
            &[("main.txt", b"main")],
        )
        .await;

        set_origin_bookmark(tx.repo_mut(), "main", main.id());
        set_local_bookmark(tx.repo_mut(), "main", main.id());
        set_origin_bookmark(tx.repo_mut(), "topic/current", current.id());
        set_origin_bookmark(tx.repo_mut(), "topic/stale", stale_pr.id());
        tx.repo_mut()
            .set_wc_commit(workspace.workspace_name().to_owned(), current.id().clone())
            .expect("set current working-copy change");

        let main_id = main.id().clone();
        let repo = tx
            .commit("arrange historical PR trunk advance workspace")
            .await
            .expect("commit");
        (workspace, repo, main_id)
    });
    let mut subject = JjWorkspace { workspace, repo };

    let outcome = subject
        .advance_trunk_for_sync()
        .expect("off-trunk protected PR does not block sync");

    assert_eq!(outcome.branch, "main");
    assert_eq!(outcome.old_short_commit_id, short_commit_id(&main_id));
    assert_eq!(outcome.new_short_commit_id, short_commit_id(&main_id));
    assert_eq!(outcome.trunk, None);
    assert!(!outcome.current_updated);
    assert!(outcome.skipped_reason.is_none());
}

#[test]
fn advance_trunk_leaves_a_fork_merge_and_its_bookmarks_alone() {
    let fixture = TestWorkspace::new("advance-trunk-fork-merge");
    let settings = user_settings().expect("settings");
    let (workspace, repo, main_id, merge_id) = pollster::block_on(async {
        let (workspace, repo) = Workspace::init_internal_git(
            &settings,
            fixture.path(),
            WorkspaceName::DEFAULT,
            gix::hash::Kind::Sha1,
        )
        .await
        .expect("initialize jj workspace");
        let root = repo.store().root_commit().await;
        let mut tx = repo.start_transaction();
        let main = write_child_with_files(
            tx.repo_mut(),
            &root,
            "fork trunk",
            &[("fork.txt", b"local")],
        )
        .await;
        let upstream = write_child_with_files(
            tx.repo_mut(),
            &root,
            "upstream trunk",
            &[("upstream.txt", b"upstream")],
        )
        .await;
        let merge = tx
            .repo_mut()
            .new_commit(
                vec![main.id().clone(), upstream.id().clone()],
                upstream.tree(),
            )
            .set_description("Merge upstream into the fork")
            .write()
            .await
            .expect("write merge");
        set_origin_bookmark(tx.repo_mut(), "main", main.id());
        set_local_bookmark(tx.repo_mut(), "main", main.id());
        set_local_bookmark(tx.repo_mut(), "fork-sync/upstream", merge.id());
        tx.repo_mut()
            .set_wc_commit(workspace.workspace_name().to_owned(), merge.id().clone())
            .expect("set current commit");
        let repo = tx
            .commit("arrange fork merge")
            .await
            .expect("commit fixture");
        (workspace, repo, main.id().clone(), merge.id().clone())
    });
    let operation = repo.op_id().clone();
    let mut subject = JjWorkspace { workspace, repo };

    let outcome = subject
        .advance_trunk_for_sync()
        .expect("merge skips optional advancement");

    assert_eq!(outcome.old_short_commit_id, short_commit_id(&main_id));
    assert_eq!(outcome.new_short_commit_id, outcome.old_short_commit_id);
    assert!(outcome.trunk.is_none());
    assert!(!outcome.current_updated);
    let reason = outcome.skipped_reason.expect("explain skipped advancement");
    assert!(reason.contains(&format!(
        "commit {} has 2 parents",
        short_commit_id(&merge_id)
    )));
    assert_eq!(subject.repo.op_id(), &operation);
    assert_eq!(
        subject.local_bookmark_commit_id("main").unwrap(),
        main_id.hex()
    );
    assert_eq!(
        subject
            .local_bookmark_commit_id("fork-sync/upstream")
            .unwrap(),
        merge_id.hex()
    );
    assert_eq!(subject.current_commit().unwrap().id(), &merge_id);
}

#[test]
fn advance_trunk_prunes_private_placeholders_and_preserves_the_working_copy() {
    let fixture = TestWorkspace::new("advance-trunk-drops-placeholders");
    let mut stack = placeholder_stack(&fixture, PlaceholderCase::Private);
    let outcome = stack
        .subject
        .advance_trunk_for_sync()
        .expect("advance through placeholders");

    assert_eq!(
        outcome.dropped_empty_changes,
        [
            short_change_id(&stack.first_empty),
            short_change_id(&stack.second_empty)
        ]
    );
    assert!(outcome.current_updated);
    let current = stack
        .subject
        .current_commit()
        .expect("current after advance");
    let target = stack.subject.load_commit(&current.parent_ids()[0]).unwrap();
    let previous = stack.subject.load_commit(&target.parent_ids()[0]).unwrap();
    assert_eq!(previous.parent_ids(), &[stack.trunk.id().clone()]);
    assert_eq!(previous.change_id(), stack.first_work.change_id());
    assert_eq!(previous.tree_ids(), stack.first_work.tree_ids());
    assert_eq!(target.change_id(), stack.second_work.change_id());
    assert_eq!(target.tree_ids(), stack.second_work.tree_ids());
    assert_eq!(current.change_id(), stack.current.change_id());
    assert_eq!(current.tree_ids(), stack.current.tree_ids());
    assert!(pollster::block_on(current.is_empty(stack.subject.repo.index())).unwrap());
    assert_eq!(
        fs::read(fixture.path().join("second.txt")).unwrap(),
        b"second"
    );

    let outgoing = stack.subject.tracked_origin_bookmark_updates().unwrap();
    assert_eq!(outgoing.len(), 1);
    let (bookmark, update) = &outgoing[0];
    assert_eq!(bookmark.as_str(), "main");
    assert_eq!(update.before.as_ref(), Some(stack.trunk.id()));
    assert_eq!(update.after.as_ref(), Some(target.id()));
}

#[test]
fn advance_trunk_creates_an_empty_child_after_publishing_the_rewritten_working_change() {
    let fixture = TestWorkspace::new("advance-trunk-active-work");
    let mut stack = placeholder_stack(&fixture, PlaceholderCase::WorkingCopyIsWork);
    let outcome = stack
        .subject
        .advance_trunk_for_sync()
        .expect("advance through placeholders");
    assert_eq!(outcome.dropped_empty_changes.len(), 2);
    let new_current = stack.subject.current_commit().unwrap();
    let new_trunk = stack
        .subject
        .load_commit(&new_current.parent_ids()[0])
        .unwrap();
    assert_ne!(new_current.change_id(), stack.current.change_id());
    assert!(pollster::block_on(new_current.is_empty(stack.subject.repo.index())).unwrap());
    assert_eq!(new_trunk.change_id(), stack.current.change_id());
    assert_eq!(new_trunk.tree_ids(), stack.current.tree_ids());
    assert_eq!(
        stack.subject.local_bookmark_commit_id("main").unwrap(),
        new_trunk.id().hex()
    );
}

#[test]
fn advance_trunk_keeps_a_placeholder_above_the_publishable_prefix() {
    let fixture = TestWorkspace::new("advance-trunk-unfinished-tail");
    let mut stack = placeholder_stack(&fixture, PlaceholderCase::UnfinishedTail);
    let outcome = stack
        .subject
        .advance_trunk_for_sync()
        .expect("publish only the complete prefix");
    assert_eq!(
        outcome.dropped_empty_changes,
        [short_change_id(&stack.first_empty)]
    );
    let current = stack.subject.current_commit().unwrap();
    let unfinished = stack.subject.load_commit(&current.parent_ids()[0]).unwrap();
    let preserved_empty = stack
        .subject
        .load_commit(&unfinished.parent_ids()[0])
        .unwrap();
    let new_trunk = stack
        .subject
        .load_commit(&preserved_empty.parent_ids()[0])
        .unwrap();
    assert_eq!(preserved_empty.change_id(), stack.second_empty.change_id());
    assert_eq!(unfinished.tree_ids(), stack.second_work.tree_ids());
    assert_eq!(new_trunk.change_id(), stack.first_work.change_id());
    assert_eq!(
        stack.subject.local_bookmark_commit_id("main").unwrap(),
        new_trunk.id().hex()
    );
}

#[test]
fn advance_trunk_does_not_prune_named_shared_or_unhelpful_placeholders() {
    for case in [
        PlaceholderCase::Described,
        PlaceholderCase::Bookmarked,
        PlaceholderCase::PublishedDescendant,
        PlaceholderCase::OtherWorkspace,
        PlaceholderCase::SideHead,
        PlaceholderCase::UnfinishedSuccessor,
    ] {
        let fixture = TestWorkspace::new("advance-trunk-keeps-placeholders");
        let mut stack = placeholder_stack(&fixture, case);
        let operation = stack.subject.repo.op_id().clone();
        let outcome = stack
            .subject
            .advance_trunk_for_sync()
            .expect("leave ineligible stack alone");
        assert!(outcome.dropped_empty_changes.is_empty(), "{case:?}");
        assert!(!outcome.current_updated, "{case:?}");
        assert_eq!(
            outcome.old_short_commit_id, outcome.new_short_commit_id,
            "{case:?}"
        );
        assert_eq!(stack.subject.repo.op_id(), &operation, "{case:?}");
    }
}

#[derive(Debug, Clone, Copy)]
enum PlaceholderCase {
    Private,
    WorkingCopyIsWork,
    UnfinishedTail,
    Described,
    Bookmarked,
    PublishedDescendant,
    OtherWorkspace,
    SideHead,
    UnfinishedSuccessor,
}

struct PlaceholderStack {
    subject: JjWorkspace,
    trunk: Commit,
    first_empty: Commit,
    second_empty: Commit,
    first_work: Commit,
    second_work: Commit,
    current: Commit,
}

/// Creates a stack with two interior placeholders and a configurable working-copy tip.
fn placeholder_stack(fixture: &TestWorkspace, case: PlaceholderCase) -> PlaceholderStack {
    pollster::block_on(async {
        let (mut workspace, repo) = Workspace::init_internal_git(
            &user_settings().unwrap(),
            fixture.path(),
            WorkspaceName::DEFAULT,
            gix::hash::Kind::Sha1,
        )
        .await
        .unwrap();
        let mut tx = repo.start_transaction();
        let root = repo.store().root_commit().await;
        let mut_repo = tx.repo_mut();
        let trunk = write_child(mut_repo, &root, "published main").await;
        let empty_description = if matches!(case, PlaceholderCase::Described) {
            "intentional empty commit"
        } else {
            ""
        };
        let first_empty = write_child(mut_repo, &trunk, empty_description).await;
        let work_description = if matches!(case, PlaceholderCase::UnfinishedSuccessor) {
            ""
        } else {
            "first change"
        };
        let first_work = write_child_with_files(
            mut_repo,
            &first_empty,
            work_description,
            &[("first.txt", b"first")],
        )
        .await;
        let second_empty = write_child(mut_repo, &first_work, "").await;
        let second_description = if matches!(case, PlaceholderCase::UnfinishedTail) {
            ""
        } else {
            "second change"
        };
        let second_work = write_child_with_files(
            mut_repo,
            &second_empty,
            second_description,
            &[("second.txt", b"second")],
        )
        .await;
        let current = if matches!(case, PlaceholderCase::WorkingCopyIsWork) {
            second_work.clone()
        } else {
            write_child(mut_repo, &second_work, "").await
        };
        set_origin_bookmark(mut_repo, "main", trunk.id());
        set_local_bookmark(mut_repo, "main", trunk.id());
        mut_repo
            .set_wc_commit(workspace.workspace_name().to_owned(), current.id().clone())
            .unwrap();
        match case {
            PlaceholderCase::Bookmarked => set_local_bookmark(mut_repo, "keep", first_empty.id()),
            PlaceholderCase::PublishedDescendant => {
                set_origin_bookmark(mut_repo, "topic", first_work.id())
            }
            PlaceholderCase::OtherWorkspace => mut_repo
                .set_wc_commit(WorkspaceNameBuf::from("other"), first_work.id().clone())
                .unwrap(),
            PlaceholderCase::SideHead => {
                write_child(mut_repo, &first_empty, "parallel work").await;
            }
            _ => {}
        }
        let repo = tx
            .commit("prepare local stack with placeholders")
            .await
            .unwrap();
        workspace
            .check_out(repo.op_id().clone(), None, &current)
            .await
            .unwrap();
        PlaceholderStack {
            subject: JjWorkspace { workspace, repo },
            trunk,
            first_empty,
            second_empty,
            first_work,
            second_work,
            current,
        }
    })
}
