use super::*;

#[test]
fn parse_remote_default_branch_reads_head_symref() {
    // Verifies: Live remote HEAD parsing extracts only the advertised branch symref.
    let output = "ref: refs/heads/master\tHEAD\n094718641101af6b44bbe4a54ac156040fe6de2c\tHEAD\n";

    assert_eq!(
        parse_remote_default_branch(output).as_deref(),
        Some("master")
    );
}

#[test]
fn fetch_trunk_uses_live_default_branch_to_break_cached_main_master_ambiguity() {
    // Verifies: Live remote HEAD breaks cached main/master ambiguity even off the selected ancestry.
    let fixture = TestWorkspace::new("fetch-main-master-default");
    let settings = user_settings().expect("settings");
    let (workspace, repo, master_id) = pollster::block_on(async {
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
        let main = write_child(tx.repo_mut(), &root, "main trunk").await;
        let master = write_child(tx.repo_mut(), &main, "master trunk").await;
        let current = write_child(tx.repo_mut(), &main, "current change").await;

        set_origin_bookmark(tx.repo_mut(), "main", main.id());
        set_origin_bookmark(tx.repo_mut(), "master", master.id());
        tx.repo_mut()
            .set_wc_commit(workspace.workspace_name().to_owned(), current.id().clone())
            .expect("set current working-copy change");

        let master_id = master.id().clone();
        let repo = tx
            .commit("arrange fetch main master default workspace")
            .await
            .expect("commit");
        (workspace, repo, master_id)
    });
    let subject = JjWorkspace { workspace, repo };
    let selection = subject
        .resolve_fetch_trunk_with_default_branch(|_| Some("master".to_owned()))
        .expect("live default branch breaks fetch trunk tie");

    assert_eq!(selection.branch, "master");
    assert_eq!(selection.commit.id(), &master_id);
    assert_eq!(
        selection.refresh_bookmarks,
        ["main".to_owned(), "master".to_owned()]
    );
}

#[test]
fn fetch_trunk_uses_cached_origin_after_sideways_trunk_rewrite() {
    // Verifies: Fetch can still select origin trunk after local main was rewritten sideways.
    let fixture = TestWorkspace::new("fetch-sideways-main-default");
    let settings = user_settings().expect("settings");
    let (workspace, repo, remote_main_id) = pollster::block_on(async {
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
        let old_base = write_child(tx.repo_mut(), &root, "old base").await;
        let remote_main = write_child(tx.repo_mut(), &old_base, "main before local rewrite").await;
        let new_base = write_child(tx.repo_mut(), &root, "new base").await;
        let local_main = tx
            .repo_mut()
            .new_commit(vec![new_base.id().clone()], new_base.tree())
            .set_change_id(remote_main.change_id().clone())
            .set_description("main after local rewrite")
            .write()
            .await
            .expect("write sideways local main rewrite");

        set_origin_bookmark(tx.repo_mut(), "main", remote_main.id());
        set_local_bookmark(tx.repo_mut(), "main", local_main.id());
        tx.repo_mut()
            .set_wc_commit(
                workspace.workspace_name().to_owned(),
                local_main.id().clone(),
            )
            .expect("set current working-copy change");

        let remote_main_id = remote_main.id().clone();
        let repo = tx
            .commit("arrange sideways main default workspace")
            .await
            .expect("commit");
        (workspace, repo, remote_main_id)
    });
    let subject = JjWorkspace { workspace, repo };
    let selection = subject
        .resolve_fetch_trunk_with_default_branch(|_| {
            panic!("cached origin trunk should not need a live default branch")
        })
        .expect("fetch selects cached origin trunk after a sideways rewrite");

    assert_eq!(selection.branch, "main");
    assert_eq!(selection.commit.id(), &remote_main_id);
    assert!(selection.refresh_bookmarks.is_empty());
}

#[test]
fn fetch_trunk_uses_origin_trunk_when_selected_stack_is_behind() {
    // Verifies: Sync selects main with zero, one, or multiple ancestor PR refs, protected or not.
    for pr_bookmark_count in [2, 1, 0] {
        let fixture = TestWorkspace::new("fetch-default-not-ancestor");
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
            let stale_pr = write_child(tx.repo_mut(), &root, "stale landed PR").await;
            let historical_base =
                write_child(tx.repo_mut(), &stale_pr, "historical trunk base").await;
            let current = write_child(tx.repo_mut(), &historical_base, "current PR head").await;
            let main = write_child(tx.repo_mut(), &historical_base, "current main trunk").await;

            set_origin_bookmark(tx.repo_mut(), "main", main.id());
            if pr_bookmark_count >= 1 {
                set_origin_bookmark(tx.repo_mut(), "topic/current", current.id());
            }
            if pr_bookmark_count >= 2 {
                set_origin_bookmark(tx.repo_mut(), "topic/stale", stale_pr.id());
            }
            set_local_bookmark(tx.repo_mut(), "topic/current", current.id());
            tx.repo_mut()
                .set_wc_commit(workspace.workspace_name().to_owned(), current.id().clone())
                .expect("set current working-copy change");

            let main_id = main.id().clone();
            let repo = tx
                .commit("arrange fetch default non-ancestor workspace")
                .await
                .expect("commit");
            (workspace, repo, main_id)
        });
        let subject = JjWorkspace { workspace, repo };

        for protected_rebase_roots in [Vec::new(), vec!["topic/current".to_owned()]] {
            let selection = subject
                .resolve_fetch_trunk(&FetchOptions {
                    protected_rebase_roots,
                })
                .expect("fetch chooses semantic trunk");

            assert_eq!(selection.branch, "main");
            assert_eq!(selection.commit.id(), &main_id);
            assert!(selection.refresh_bookmarks.is_empty());
        }
    }
}

#[test]
fn fetch_rebase_uses_jj_rewrite_mapping_before_trunk_repair() {
    // Verifies: fetch lets jj apply remote rewrite mappings, then resolves trunk children by change id.
    let fixture = TestWorkspace::new("fetch-change-id-trunk-child");
    let settings = user_settings().expect("settings");
    pollster::block_on(async {
        let (_workspace, repo) = Workspace::init_internal_git(
            &settings,
            fixture.path(),
            WorkspaceName::DEFAULT,
            gix::hash::Kind::Sha1,
        )
        .await
        .expect("initialize jj workspace");
        let root = repo.store().root_commit().await;
        let mut tx = repo.start_transaction();
        let old_trunk = write_child(tx.repo_mut(), &root, "old main trunk").await;
        let local_child = write_child(tx.repo_mut(), &old_trunk, "local child").await;
        let updated_trunk = tx
            .repo_mut()
            .new_commit(vec![root.id().clone()], root.tree())
            .set_change_id(old_trunk.change_id().clone())
            .set_description("updated main trunk")
            .write()
            .await
            .expect("write updated trunk with preserved change id");
        let trunk_children =
            collect_trunk_child_changes(tx.repo(), old_trunk.id(), &RevsetExpression::none())
                .expect("collect trunk child changes");

        tx.repo_mut()
            .set_rewritten_commit(old_trunk.id().clone(), updated_trunk.id().clone());
        let stats = rebase_trunk_child_changes_onto_updated_trunk(
            tx.repo_mut(),
            &trunk_children,
            &updated_trunk,
            &RevsetExpression::none(),
            &BTreeMap::new(),
            &HashSet::new(),
            &mut |_| {},
        )
        .await
        .expect("jj rewrite mapping is applied before trunk repair");

        assert_eq!(stats.rebased_descendants, 1);
        assert_eq!(stats.rebased_trunk_children, 0);
        assert_eq!(stats.skipped_trunk_children, 1);
        let visible = pollster::block_on(tx.repo().resolve_change_id(local_child.change_id()))
            .expect("change id resolves")
            .expect("change remains visible")
            .into_visible()
            .expect("visible child commit");
        assert_eq!(visible.len(), 1);
        let rebased_child = load_commit_from_repo(tx.repo(), &visible[0]).expect("load child");
        assert_eq!(rebased_child.parent_ids(), &[updated_trunk.id().clone()]);
    });
}

#[test]
fn fetch_rebase_skips_protected_trunk_child_subtree() {
    // Verifies: PR-aware sync can preserve a green trunk-child PR and its descendants.
    let fixture = TestWorkspace::new("fetch-protected-trunk-child");
    let settings = user_settings().expect("settings");
    pollster::block_on(async {
        let (_workspace, repo) = Workspace::init_internal_git(
            &settings,
            fixture.path(),
            WorkspaceName::DEFAULT,
            gix::hash::Kind::Sha1,
        )
        .await
        .expect("initialize jj workspace");
        let root = repo.store().root_commit().await;
        let mut tx = repo.start_transaction();
        let old_trunk = write_child(tx.repo_mut(), &root, "old main trunk").await;
        let protected_child = write_child(tx.repo_mut(), &old_trunk, "protected child").await;
        let protected_descendant =
            write_child(tx.repo_mut(), &protected_child, "protected descendant").await;
        let updated_trunk = write_child(tx.repo_mut(), &root, "updated main trunk").await;
        let trunk_children =
            collect_trunk_child_changes(tx.repo(), old_trunk.id(), &RevsetExpression::none())
                .expect("collect trunk child changes");
        let protected_rebase_roots =
            BTreeMap::from([(protected_child.change_id().clone(), "topic/root".to_owned())]);

        let stats = rebase_trunk_child_changes_onto_updated_trunk(
            tx.repo_mut(),
            &trunk_children,
            &updated_trunk,
            &RevsetExpression::none(),
            &protected_rebase_roots,
            &HashSet::new(),
            &mut |_| {},
        )
        .await
        .expect("protected child is skipped");

        assert_eq!(stats.rebased_trunk_children, 0);
        assert_eq!(stats.rebased_descendants, 0);
        assert_eq!(stats.skipped_trunk_children, 1);
        let visible_child =
            pollster::block_on(tx.repo().resolve_change_id(protected_child.change_id()))
                .expect("change id resolves")
                .expect("protected child remains visible")
                .into_visible()
                .expect("visible child commit");
        let visible_descendant = pollster::block_on(
            tx.repo()
                .resolve_change_id(protected_descendant.change_id()),
        )
        .expect("change id resolves")
        .expect("protected descendant remains visible")
        .into_visible()
        .expect("visible descendant commit");
        let child = load_commit_from_repo(tx.repo(), &visible_child[0]).expect("load child");
        let descendant =
            load_commit_from_repo(tx.repo(), &visible_descendant[0]).expect("load descendant");
        assert_eq!(child.parent_ids(), &[old_trunk.id().clone()]);
        assert_eq!(descendant.parent_ids(), &[child.id().clone()]);
    });
}

#[test]
fn fetch_rebase_moves_descendants_of_landed_trunk_child_to_updated_trunk() {
    // Verifies: once a previously protected root lands, local children move onto current trunk.
    let fixture = TestWorkspace::new("fetch-landed-trunk-child-descendants");
    let settings = user_settings().expect("settings");
    pollster::block_on(async {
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
        let old_trunk = write_child(tx.repo_mut(), &root, "old hypothetical trunk").await;
        let landed_child = write_child(tx.repo_mut(), &old_trunk, "landed hypothetical root").await;
        let empty_default = write_child(tx.repo_mut(), &landed_child, "").await;
        let follow_up = write_child(tx.repo_mut(), &empty_default, "hypothetical follow-up").await;
        let updated_trunk =
            write_child(tx.repo_mut(), &landed_child, "updated hypothetical trunk").await;
        let trunk_children =
            collect_trunk_child_changes(tx.repo(), old_trunk.id(), &RevsetExpression::none())
                .expect("collect trunk child changes");
        let protected_rebase_roots = BTreeMap::from([(
            landed_child.change_id().clone(),
            "hypothetical/root".to_owned(),
        )]);
        tx.repo_mut()
            .set_wc_commit(
                workspace.workspace_name().to_owned(),
                empty_default.id().clone(),
            )
            .expect("set working-copy commit");

        let stats = rebase_trunk_child_changes_onto_updated_trunk(
            tx.repo_mut(),
            &trunk_children,
            &updated_trunk,
            &RevsetExpression::none(),
            &protected_rebase_roots,
            &HashSet::new(),
            &mut |_| {},
        )
        .await
        .expect("landed descendants rebase");

        assert_eq!(stats.skipped_trunk_children, 1);
        assert_eq!(stats.rebased_trunk_children, 1);
        assert_eq!(stats.rebased_descendants, 1);
        let visible_default =
            pollster::block_on(tx.repo().resolve_change_id(empty_default.change_id()))
                .expect("default change id resolves")
                .expect("default remains visible")
                .into_visible()
                .expect("visible default commit");
        let visible_follow_up =
            pollster::block_on(tx.repo().resolve_change_id(follow_up.change_id()))
                .expect("follow-up change id resolves")
                .expect("follow-up remains visible")
                .into_visible()
                .expect("visible follow-up commit");
        let default = load_commit_from_repo(tx.repo(), &visible_default[0]).expect("load default");
        let follow_up =
            load_commit_from_repo(tx.repo(), &visible_follow_up[0]).expect("load follow-up");
        assert_eq!(default.parent_ids(), &[updated_trunk.id().clone()]);
        assert_eq!(follow_up.parent_ids(), &[default.id().clone()]);
        assert_eq!(
            tx.repo()
                .view()
                .get_wc_commit_id(workspace.workspace_name()),
            Some(default.id())
        );
    });
}

#[test]
fn fetch_rebase_recovers_previously_protected_historical_stacks() {
    // Verifies: force sync rediscovers protected stacks after trunk advanced, even without a new fetch.
    let fixture = TestWorkspace::new("fetch-historical-protected-stacks");
    let settings = user_settings().expect("settings");
    pollster::block_on(async {
        let (_workspace, repo) = Workspace::init_internal_git(
            &settings,
            fixture.path(),
            WorkspaceName::DEFAULT,
            gix::hash::Kind::Sha1,
        )
        .await
        .expect("initialize jj workspace");
        let root = repo.store().root_commit().await;
        let mut tx = repo.start_transaction();
        let old_trunk = write_child(tx.repo_mut(), &root, "old trunk").await;
        let merged_root = write_child_with_files(
            tx.repo_mut(),
            &old_trunk,
            "will land",
            &[("landed.txt", b"landed")],
        )
        .await;
        let merged_follow_up = write_child_with_files(
            tx.repo_mut(),
            &merged_root,
            "unmerged follow-up",
            &[("follow-up.txt", b"follow-up")],
        )
        .await;
        let unmerged_root = write_child_with_files(
            tx.repo_mut(),
            &old_trunk,
            "still open",
            &[("open.txt", b"open")],
        )
        .await;
        let unmerged_follow_up = write_child_with_files(
            tx.repo_mut(),
            &unmerged_root,
            "open follow-up",
            &[("other-follow-up.txt", b"other follow-up")],
        )
        .await;
        let protected = BTreeMap::from([
            (merged_root.change_id().clone(), "topic/merged".to_owned()),
            (unmerged_root.change_id().clone(), "topic/open".to_owned()),
        ]);
        let immutable = ResolvedRevsetExpression::commit(old_trunk.id().clone()).ancestors();
        let children = collect_trunk_child_changes(tx.repo(), old_trunk.id(), &immutable)
            .expect("collect original roots");
        let advanced_trunk = write_child_with_files(
            tx.repo_mut(),
            &old_trunk,
            "advanced trunk",
            &[("upstream.txt", b"upstream")],
        )
        .await;
        let stats = rebase_trunk_child_changes_onto_updated_trunk(
            tx.repo_mut(),
            &children,
            &advanced_trunk,
            &immutable,
            &protected,
            &HashSet::new(),
            &mut |_| {},
        )
        .await
        .expect("protected stacks stay on old trunk");
        assert_eq!(stats.skipped_trunk_children, 2);
        assert_eq!(
            visible_fetch_commit(tx.repo(), &merged_root).id(),
            merged_root.id()
        );
        assert_eq!(
            visible_fetch_commit(tx.repo(), &unmerged_root).id(),
            unmerged_root.id()
        );

        let children = collect_trunk_child_changes(tx.repo(), advanced_trunk.id(), &immutable)
            .expect("rediscover historical roots");
        assert_eq!(children.len(), 2);
        let stats = rebase_trunk_child_changes_onto_updated_trunk(
            tx.repo_mut(),
            &children,
            &advanced_trunk,
            &immutable,
            &protected,
            &HashSet::new(),
            &mut |_| {},
        )
        .await
        .expect("normal sync still protects historical roots");
        assert_eq!(stats.skipped_trunk_children, 2);
        assert_eq!(stats.rebased_trunk_children, 0);

        // The squash merge is already fetched, and the old PR root has no bookmark.
        let landed_trunk = write_child_with_files(
            tx.repo_mut(),
            &advanced_trunk,
            "squash merge",
            &[("landed.txt", b"landed")],
        )
        .await;
        let children = collect_trunk_child_changes(tx.repo(), landed_trunk.id(), &immutable)
            .expect("collect roots with unchanged trunk");
        let stats = rebase_trunk_child_changes_onto_updated_trunk(
            tx.repo_mut(),
            &children,
            &landed_trunk,
            &immutable,
            &BTreeMap::new(),
            &HashSet::new(),
            &mut |_| {},
        )
        .await
        .expect("force sync recovers both stacks");

        assert_eq!(stats.abandoned_empty_commits, 1);
        assert_eq!(stats.rebased_trunk_children, 1);
        assert_eq!(stats.rebased_descendants, 2);
        let visible_merged =
            pollster::block_on(tx.repo().resolve_change_id(merged_root.change_id()))
                .expect("merged change resolves")
                .and_then(|targets| targets.into_visible())
                .unwrap_or_default();
        assert!(visible_merged.is_empty());
        let merged_follow_up = visible_fetch_commit(tx.repo(), &merged_follow_up);
        let unmerged_root = visible_fetch_commit(tx.repo(), &unmerged_root);
        let unmerged_follow_up = visible_fetch_commit(tx.repo(), &unmerged_follow_up);
        assert_eq!(merged_follow_up.parent_ids(), &[landed_trunk.id().clone()]);
        assert_eq!(unmerged_root.parent_ids(), &[landed_trunk.id().clone()]);
        assert_eq!(
            unmerged_follow_up.parent_ids(),
            &[unmerged_root.id().clone()]
        );
        assert!(!merged_follow_up.has_conflict());
        assert!(!unmerged_root.has_conflict());
        assert!(!unmerged_follow_up.has_conflict());
    });
}

#[test]
fn fetch_root_selection_excludes_immutable_unrelated_and_nested_changes() {
    // Verifies: historical discovery neither moves other histories nor selects a stack twice.
    let fixture = TestWorkspace::new("fetch-historical-root-selection");
    let settings = user_settings().expect("settings");
    pollster::block_on(async {
        let (_workspace, repo) = Workspace::init_internal_git(
            &settings,
            fixture.path(),
            WorkspaceName::DEFAULT,
            gix::hash::Kind::Sha1,
        )
        .await
        .expect("initialize jj workspace");
        let root = repo.store().root_commit().await;
        let mut tx = repo.start_transaction();
        let old_trunk = write_child(tx.repo_mut(), &root, "old trunk").await;
        let historical = write_child(tx.repo_mut(), &old_trunk, "historical root").await;
        let nested = write_child(tx.repo_mut(), &historical, "nested change").await;
        let immutable_root = write_child(tx.repo_mut(), &old_trunk, "immutable branch").await;
        let immutable_child =
            write_child(tx.repo_mut(), &immutable_root, "other branch child").await;
        let unrelated = write_child(tx.repo_mut(), &root, "unrelated history").await;
        let unrelated_child = write_child(tx.repo_mut(), &unrelated, "unrelated child").await;
        let trunk = write_child(tx.repo_mut(), &old_trunk, "current trunk").await;
        let current = write_child(tx.repo_mut(), &trunk, "current root").await;
        let merge = tx
            .repo_mut()
            .new_commit(vec![nested.id().clone(), trunk.id().clone()], nested.tree())
            .set_description("merge trunk into historical stack")
            .write()
            .await
            .expect("write merge child");
        let immutable = ResolvedRevsetExpression::commits(vec![
            trunk.id().clone(),
            immutable_root.id().clone(),
        ])
        .ancestors();

        let children = collect_trunk_child_changes(tx.repo(), trunk.id(), &immutable)
            .expect("collect mutable stack roots");
        assert_eq!(
            children
                .iter()
                .map(|child| child.commit_id.clone())
                .collect::<HashSet<_>>(),
            HashSet::from([historical.id().clone(), current.id().clone()]),
        );
        let stats = rebase_trunk_child_changes_onto_updated_trunk(
            tx.repo_mut(),
            &children,
            &trunk,
            &immutable,
            &BTreeMap::new(),
            &HashSet::new(),
            &mut |_| {},
        )
        .await
        .expect("only historical stack rebases");
        assert_eq!(stats.rebased_trunk_children, 1);
        assert_eq!(stats.rebased_descendants, 2);
        assert_eq!(stats.skipped_trunk_children, 1);
        for unchanged in [
            &immutable_root,
            &immutable_child,
            &unrelated,
            &unrelated_child,
            &current,
        ] {
            assert_eq!(
                visible_fetch_commit(tx.repo(), unchanged).id(),
                unchanged.id()
            );
        }
        let historical = visible_fetch_commit(tx.repo(), &historical);
        let nested = visible_fetch_commit(tx.repo(), &nested);
        let merge = visible_fetch_commit(tx.repo(), &merge);
        assert_eq!(historical.parent_ids(), &[trunk.id().clone()]);
        assert_eq!(nested.parent_ids(), &[historical.id().clone()]);
        assert_eq!(
            merge.parent_ids(),
            &[nested.id().clone(), trunk.id().clone()]
        );
    });
}

#[test]
fn fetch_rebase_recovers_descendants_when_landed_root_is_already_in_trunk() {
    // Verifies: historical discovery also handles a previously fetched non-squash merge.
    let fixture = TestWorkspace::new("fetch-historical-landed-root");
    let settings = user_settings().expect("settings");
    pollster::block_on(async {
        let (_workspace, repo) = Workspace::init_internal_git(
            &settings,
            fixture.path(),
            WorkspaceName::DEFAULT,
            gix::hash::Kind::Sha1,
        )
        .await
        .expect("initialize jj workspace");
        let root = repo.store().root_commit().await;
        let mut tx = repo.start_transaction();
        let old_trunk = write_child(tx.repo_mut(), &root, "old trunk").await;
        let landed = write_child(tx.repo_mut(), &old_trunk, "landed root").await;
        let follow_up = write_child_with_files(
            tx.repo_mut(),
            &landed,
            "unmerged follow-up",
            &[("follow-up.txt", b"follow-up")],
        )
        .await;
        let trunk = write_child(tx.repo_mut(), &landed, "current trunk").await;
        let immutable = ResolvedRevsetExpression::commit(trunk.id().clone()).ancestors();
        let children = collect_trunk_child_changes(tx.repo(), trunk.id(), &immutable)
            .expect("collect historical follow-up");
        let stats = rebase_trunk_child_changes_onto_updated_trunk(
            tx.repo_mut(),
            &children,
            &trunk,
            &immutable,
            &BTreeMap::new(),
            &HashSet::new(),
            &mut |_| {},
        )
        .await
        .expect("follow-up rebases");
        assert_eq!(stats.rebased_trunk_children, 1);
        assert_eq!(visible_fetch_commit(tx.repo(), &landed).id(), landed.id());
        assert_eq!(
            visible_fetch_commit(tx.repo(), &follow_up).parent_ids(),
            &[trunk.id().clone()]
        );
    });
}

/// Resolves a test change after fetch has rewritten its commit.
fn visible_fetch_commit(repo: &dyn jj_lib::repo::Repo, original: &Commit) -> Commit {
    let visible = pollster::block_on(repo.resolve_change_id(original.change_id()))
        .expect("change resolves")
        .expect("change remains visible")
        .into_visible()
        .expect("visible commits");
    assert_eq!(visible.len(), 1);
    load_commit_from_repo(repo, &visible[0]).expect("load visible commit")
}

#[test]
fn fetch_repair_moves_abandoned_other_workspace_to_updated_trunk() {
    // Verifies: if Git import abandons another workspace's landed head, fetch reparents
    // jj's empty replacement workspace commit from old trunk to the updated trunk.
    let fixture = TestWorkspace::new("fetch-repair-abandoned-other-workspace");
    let settings = user_settings().expect("settings");
    pollster::block_on(async {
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
        let old_trunk = write_child(tx.repo_mut(), &root, "old main trunk").await;
        let runner_current = write_child(tx.repo_mut(), &old_trunk, "running workspace head").await;
        let abandoned_current = write_child_with_files(
            tx.repo_mut(),
            &old_trunk,
            "landed other workspace head",
            &[("feature.txt", b"landed")],
        )
        .await;
        let updated_trunk = write_child(tx.repo_mut(), &old_trunk, "updated main trunk").await;
        let other_workspace = WorkspaceNameBuf::from("other-workspace");

        tx.repo_mut()
            .set_wc_commit(
                workspace.workspace_name().to_owned(),
                runner_current.id().clone(),
            )
            .expect("set running working-copy commit");
        tx.repo_mut()
            .set_wc_commit(other_workspace.clone(), abandoned_current.id().clone())
            .expect("set other working-copy commit");
        let workspaces_before = collect_workspace_current_commits(tx.repo());

        tx.repo_mut().record_abandoned_commit(&abandoned_current);
        tx.repo_mut()
            .rebase_descendants_with_options(
                &RevsetExpression::none(),
                &RebaseOptions::default(),
                |_, _| {},
            )
            .await
            .expect("import rewrite creates replacement workspace commit");
        let replacement_id = tx
            .repo()
            .view()
            .get_wc_commit_id(&other_workspace)
            .expect("other workspace has replacement commit")
            .clone();
        let replacement =
            load_commit_from_repo(tx.repo(), &replacement_id).expect("load replacement");
        assert_eq!(replacement.parent_ids(), &[old_trunk.id().clone()]);
        assert!(replacement
            .is_discardable(tx.repo().index())
            .await
            .expect("replacement is discardable"));

        let stats = repair_fetch_working_copies(
            tx.repo_mut(),
            &workspaces_before,
            workspace.workspace_name(),
            old_trunk.id(),
            &updated_trunk,
            &HashSet::from([abandoned_current.id().clone()]),
        )
        .await
        .expect("repair abandoned workspace replacement");

        assert_eq!(stats.repaired_workspaces, 1);
        assert!(!stats.current_repaired);
        let repaired_id = tx
            .repo()
            .view()
            .get_wc_commit_id(&other_workspace)
            .expect("other workspace remains present");
        let repaired = load_commit_from_repo(tx.repo(), repaired_id).expect("load repaired");
        assert_eq!(repaired.parent_ids(), &[updated_trunk.id().clone()]);
        tx.commit("repair abandoned workspace replacement")
            .await
            .expect("repair transaction commits cleanly");
    });
}

#[test]
fn fetch_repair_moves_abandoned_current_workspace_to_updated_trunk() {
    // Verifies: when the running workspace's landed head is abandoned by Git import,
    // fetch repairs jj's empty replacement and reports the current workspace changed.
    let fixture = TestWorkspace::new("fetch-repair-abandoned-current-workspace");
    let settings = user_settings().expect("settings");
    pollster::block_on(async {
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
        let old_trunk = write_child(tx.repo_mut(), &root, "old main trunk").await;
        let abandoned_current = write_child_with_files(
            tx.repo_mut(),
            &old_trunk,
            "landed current workspace head",
            &[("feature.txt", b"landed")],
        )
        .await;
        let updated_trunk = write_child(tx.repo_mut(), &old_trunk, "updated main trunk").await;

        tx.repo_mut()
            .set_wc_commit(
                workspace.workspace_name().to_owned(),
                abandoned_current.id().clone(),
            )
            .expect("set current working-copy commit");
        let workspaces_before = collect_workspace_current_commits(tx.repo());

        tx.repo_mut().record_abandoned_commit(&abandoned_current);
        tx.repo_mut()
            .rebase_descendants_with_options(
                &RevsetExpression::none(),
                &RebaseOptions::default(),
                |_, _| {},
            )
            .await
            .expect("import rewrite creates replacement workspace commit");

        let stats = repair_fetch_working_copies(
            tx.repo_mut(),
            &workspaces_before,
            workspace.workspace_name(),
            old_trunk.id(),
            &updated_trunk,
            &HashSet::from([abandoned_current.id().clone()]),
        )
        .await
        .expect("repair abandoned current workspace replacement");

        assert_eq!(stats.repaired_workspaces, 1);
        assert!(stats.current_repaired);
        let repaired_id = tx
            .repo()
            .view()
            .get_wc_commit_id(workspace.workspace_name())
            .expect("current workspace remains present");
        let repaired = load_commit_from_repo(tx.repo(), repaired_id).expect("load repaired");
        assert_eq!(repaired.parent_ids(), &[updated_trunk.id().clone()]);
        tx.commit("repair abandoned current workspace replacement")
            .await
            .expect("repair transaction commits cleanly");
    });
}

#[test]
fn fetch_origin_refs_selects_trunk_tracked_and_refresh_bookmarks_only() {
    // Verifies: Fetch avoids enumerating every remote bookmark while still pruning stale candidates.
    let fixture = TestWorkspace::new("fetch-tracked-bookmarks");
    let settings = user_settings().expect("settings");
    pollster::block_on(async {
        let (_workspace, repo) = Workspace::init_internal_git(
            &settings,
            fixture.path(),
            WorkspaceName::DEFAULT,
            gix::hash::Kind::Sha1,
        )
        .await
        .expect("initialize jj workspace");
        let root = repo.store().root_commit().await;
        let mut tx = repo.start_transaction();
        let trunk = write_child(tx.repo_mut(), &root, "main trunk").await;
        let pr = write_child(tx.repo_mut(), &trunk, "tracked pr").await;
        let old = write_child(tx.repo_mut(), &trunk, "untracked old branch").await;

        set_origin_bookmark(tx.repo_mut(), "main", trunk.id());
        set_origin_bookmark(tx.repo_mut(), "example-user/pr", pr.id());
        set_untracked_origin_bookmark(tx.repo_mut(), "old-branch", old.id());

        assert_eq!(
            tracked_origin_bookmarks(tx.repo_mut(), "main", &["stale-main".to_owned()]),
            vec![
                "example-user/pr".to_owned(),
                "main".to_owned(),
                "stale-main".to_owned(),
            ]
        );
    });
}
