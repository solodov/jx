use super::*;

#[test]
fn fetch_restacks_each_fork_stack_only_when_its_own_published_base_advances() {
    let fixture = TestWorkspace::new("fetch-split-fork");
    let origin = fixture.path().join("origin.git");
    let upstream = fixture.path().join("upstream.git");
    for path in [&origin, &upstream] {
        run_git(["init", "--bare", path.to_str().unwrap()]);
    }
    git_in(&origin, ["symbolic-ref", "HEAD", "refs/heads/acme"]);
    git_in(&upstream, ["symbolic-ref", "HEAD", "refs/heads/main"]);

    let checkout = fixture.path().join("checkout");
    fs::create_dir(&checkout).expect("create checkout");
    let (subject, commits) = pollster::block_on(async {
        let (mut workspace, repo) = Workspace::init_internal_git(
            &log_test_settings().unwrap(),
            &checkout,
            WorkspaceName::DEFAULT,
            gix::hash::Kind::Sha1,
        )
        .await
        .expect("initialize checkout");
        let mut tx = repo.start_transaction();
        let root = repo.store().root_commit().await;
        let mut_repo = tx.repo_mut();
        let base = write_child(mut_repo, &root, "common history").await;
        let main = write_child(mut_repo, &base, "published main").await;
        let fork = write_child_with_files(
            mut_repo,
            &base,
            "first published fork commit",
            &[("fork.txt", b"published fork")],
        )
        .await;
        let acme = write_merge(mut_repo, &fork, &main).await;
        let main_work = write_child_with_files(
            mut_repo,
            &main,
            "local main work",
            &[("main-local.txt", b"local main")],
        )
        .await;
        let acme_work = write_child_with_files(
            mut_repo,
            &acme,
            "local Acme work",
            &[("acme-local.txt", b"local acme")],
        )
        .await;
        let current = write_child(mut_repo, &acme_work, "").await;
        let ambiguous = write_child(mut_repo, &base, "work off shared history").await;
        let landed = write_child(mut_repo, &main, "first commit of another local stack").await;
        let followup = write_child(mut_repo, &landed, "local follow-up").await;
        let main_next = write_child_with_files(
            mut_repo,
            &landed,
            "incoming main",
            &[("upstream.txt", b"new upstream")],
        )
        .await;
        let acme_next = write_merge(mut_repo, &acme, &main_next).await;
        // Seed the cached view as it would look after cloning and fetching upstream.
        set_origin_bookmark(mut_repo, "acme", acme.id());
        set_origin_bookmark(mut_repo, "main", main.id());
        set_origin_bookmark(mut_repo, "topic/acme", acme_work.id());
        set_remote_bookmark_with_state(
            mut_repo,
            "upstream",
            "main",
            main.id(),
            RemoteRefState::New,
        );
        set_local_bookmark(mut_repo, "acme", acme.id());
        set_local_bookmark(mut_repo, "main", main_work.id());
        set_local_bookmark(mut_repo, "topic/acme", acme_work.id());
        set_local_bookmark(mut_repo, "topic/main", main_work.id());
        set_local_bookmark(mut_repo, "topic/ambiguous", ambiguous.id());
        set_local_bookmark(mut_repo, "topic/followup", followup.id());
        mut_repo
            .set_wc_commit(workspace.workspace_name().to_owned(), current.id().clone())
            .expect("set working-copy commit");
        export_git_refs(mut_repo).expect("export bookmarks");
        let repo = tx.commit("prepare split fork").await.expect("commit setup");
        workspace
            .check_out(repo.op_id().clone(), None, &current)
            .await
            .expect("check out local Acme work");
        (
            JjWorkspace { workspace, repo },
            [
                main, acme, fork, main_work, acme_work, current, ambiguous, main_next, acme_next,
                followup,
            ],
        )
    });
    let [main, acme, fork, main_work, acme_work, current, ambiguous, main_next, acme_next, followup] =
        commits;
    let git_dir = git::get_git_repo(subject.repo.store())
        .unwrap()
        .path()
        .to_owned();
    git_in(
        &git_dir,
        ["remote", "add", "origin", origin.to_str().unwrap()],
    );
    git_in(
        &git_dir,
        ["remote", "add", "upstream", upstream.to_str().unwrap()],
    );
    let mut subject = JjWorkspace::load(&checkout).expect("reload backing Git config");
    publish(&git_dir, &upstream, "main", &main);
    publish(&git_dir, &origin, "main", &main);
    publish(&git_dir, &origin, "acme", &acme);
    publish(&git_dir, &origin, "topic/acme", &acme_work);

    let render_log = |subject: &JjWorkspace| {
        render_current_workspace_log(
            &subject.workspace,
            &subject.repo,
            &checkout,
            &[],
            &mut LogTimings::default(),
        )
        .expect("render fork log")
    };
    assert!(render_log(&subject).contains("first published fork commit"));
    let fetch = subject.fetch_origin().expect("fetch unchanged fork");
    assert_eq!(fetch.branch, "acme");
    assert_eq!(fetch.fork.as_ref().unwrap().mirror, "main");
    assert!(fetch.rebased_commits.is_empty());
    assert_eq!(subject.current_commit().unwrap().id(), current.id());
    assert_eq!(local_head(&subject, "topic/acme").id(), acme_work.id());
    assert_eq!(local_head(&subject, "topic/main").id(), main_work.id());

    let offline_origin = fixture.path().join("offline-origin.git");
    fs::rename(&origin, &offline_origin).expect("disconnect origin");
    let log = render_log(&subject);
    assert!(log.contains("merge upstream into Acme"), "{log}");
    assert!(log.contains("published main"), "{log}");
    assert!(log.contains("local main work"), "{log}");
    assert!(log.contains("local Acme work"), "{log}");
    assert!(!log.contains("first published fork commit"), "{log}");
    assert!(!log.contains("common history"), "{log}");
    fs::rename(&offline_origin, &origin).expect("reconnect origin");

    let bulk_status = subject
        .global_sync_status_facts()
        .expect("bulk preflight on a merge-based fork");
    assert_eq!(
        bulk_status
            .remotes
            .iter()
            .map(|facts| (facts.branch.as_str(), facts.local_ahead_by))
            .collect::<Vec<_>>(),
        [("acme", 1), ("main", 0)]
    );
    assert!(!subject
        .is_empty_working_copy_child_of_origin_trunk()
        .unwrap());
    let remote_status = subject
        .status_facts(["origin", "upstream"])
        .expect("remote status on a merge-based fork");
    assert_eq!(
        remote_status
            .remotes
            .iter()
            .map(|facts| (
                facts.remote.as_str(),
                facts.branch.as_str(),
                facts.local_ahead_by
            ))
            .collect::<Vec<_>>(),
        [("origin", "acme", 1), ("upstream", "main", 1)]
    );

    let config = subject.workspace.repo_path().join("config.toml");
    fs::write(&config, "[revsets]\nlog = '::acme@origin'\n").expect("set custom log revset");
    let configured = JjWorkspace::load(&checkout).expect("read custom log configuration");
    assert!(render_log(&configured).contains("first published fork commit"));
    fs::remove_file(&config).expect("restore default log configuration");

    publish(&git_dir, &origin, "main", &main_next);
    let fetch = subject.fetch_origin().expect("sync newer mirror");
    let main_rebased = local_head(&subject, "topic/main");
    assert_eq!(main_rebased.change_id(), main_work.change_id());
    assert_eq!(main_rebased.parent_ids(), &[main_next.id().clone()]);
    assert!(!main_rebased.has_conflict());
    assert_eq!(subject.current_commit().unwrap().id(), current.id());
    assert_eq!(local_head(&subject, "main").id(), main_rebased.id());
    let followup_rebased = local_head(&subject, "topic/followup");
    assert_eq!(followup_rebased.change_id(), followup.change_id());
    assert_eq!(followup_rebased.parent_ids(), &[main_next.id().clone()]);
    assert_eq!(local_head(&subject, "topic/acme").id(), acme_work.id());
    assert_eq!(local_head(&subject, "topic/ambiguous").id(), ambiguous.id());
    assert!(fetch.fork.unwrap().skipped[0].contains("cannot tell which published branch"));

    publish(&git_dir, &origin, "acme", &acme_next);
    subject.fetch_origin().expect("sync newer Acme");
    let acme_rebased = local_head(&subject, "topic/acme");
    assert_eq!(acme_rebased.change_id(), acme_work.change_id());
    assert_eq!(acme_rebased.parent_ids(), &[acme_next.id().clone()]);
    let new_current = subject.current_commit().unwrap();
    assert_eq!(new_current.change_id(), current.change_id());
    assert_eq!(new_current.parent_ids(), &[acme_rebased.id().clone()]);
    assert!(!new_current.has_conflict());
    assert_eq!(local_head(&subject, "acme").id(), acme_next.id());
    assert_eq!(local_head(&subject, "topic/main").id(), main_rebased.id());
    for published in [&main, &fork, &acme, &main_next, &acme_next] {
        let visible = pollster::block_on(subject.repo.resolve_change_id(published.change_id()))
            .unwrap()
            .unwrap();
        let versions = visible
            .visible_with_offsets()
            .map(|(_, id)| id)
            .collect::<Vec<_>>();
        assert_eq!(versions, vec![published.id()]);
    }

    let advance = subject
        .advance_trunk_for_sync()
        .expect("advance the fork trunk");
    assert_eq!(advance.branch, "acme");
    assert!(advance.skipped_reason.is_none());
    assert_eq!(local_head(&subject, "acme").id(), acme_rebased.id());
    assert_eq!(local_head(&subject, "main").id(), main_rebased.id());

    let push = subject.push_syncable_tracked().expect("ordinary sync push");
    assert_eq!(
        push.pushed.pushed_refs, 2,
        "pushes the fork default and tracked topic"
    );
    for branch in ["acme", "topic/acme"] {
        assert_eq!(
            git_in(&origin, ["rev-parse", branch]).trim(),
            acme_rebased.id().hex()
        );
    }
    assert!(
        matches!(subject.push_syncable_revision(Some("main")), Err(JjError::SyncUpstreamMirror { branch }) if branch == "main")
    );
    assert_eq!(
        git_in(&origin, ["rev-parse", "main"]).trim(),
        main_next.id().hex()
    );

    let next_acme = pollster::block_on(async {
        let mut tx = subject.repo.start_transaction();
        let next = write_child_with_files(
            tx.repo_mut(),
            &acme_rebased,
            "another Acme change",
            &[("next.txt", b"next Acme change")],
        )
        .await;
        set_local_bookmark(tx.repo_mut(), "acme", next.id());
        subject.repo = tx.commit("prepare selected Acme push").await.unwrap();
        next
    });
    let push = subject
        .push_syncable_revision(Some("acme"))
        .expect("sync selected fork default");
    assert_eq!(push.pushed.pushed_refs, 1);
    assert_eq!(
        git_in(&origin, ["rev-parse", "acme"]).trim(),
        next_acme.id().hex()
    );

    let mut tx = subject.repo.start_transaction();
    set_local_bookmark(tx.repo_mut(), "acme", main_rebased.id());
    subject.repo = pollster::block_on(tx.commit("arrange a sideways Acme bookmark")).unwrap();
    for result in [
        subject.push_syncable_tracked(),
        subject.push_syncable_revision(Some("acme")),
    ] {
        assert!(
            matches!(result, Err(JjError::SyncForkNotFastForward { branch }) if branch == "acme")
        );
    }
    let mut tx = subject.repo.start_transaction();
    tx.repo_mut()
        .set_local_bookmark_target(RefName::new("acme"), RefTarget::absent());
    subject.repo = pollster::block_on(tx.commit("arrange a deleted Acme bookmark")).unwrap();
    assert!(
        matches!(subject.push_syncable_tracked(), Err(JjError::SyncForkNotFastForward { branch }) if branch == "acme")
    );
    assert_eq!(
        git_in(&origin, ["rev-parse", "acme"]).trim(),
        next_acme.id().hex()
    );

    git_in(&origin, ["update-ref", "refs/heads/main", &main.id().hex()]);
    let fetch = subject
        .fetch_origin()
        .expect("fetch a non-fast-forward mirror update");
    assert!(fetch.rebased_commits.is_empty());
    assert!(fetch
        .fork
        .unwrap()
        .skipped
        .iter()
        .any(|reason| reason.contains("did not fast-forward")));
    assert_eq!(local_head(&subject, "topic/main").id(), main_rebased.id());
    assert_eq!(subject.current_commit().unwrap().id(), new_current.id());

    for base in [&next_acme, &main] {
        subject.repo = pollster::block_on(async {
            let mut tx = subject.repo.start_transaction();
            let empty = write_child(tx.repo_mut(), base, "").await;
            tx.repo_mut()
                .set_wc_commit(
                    subject.workspace.workspace_name().to_owned(),
                    empty.id().clone(),
                )
                .unwrap();
            tx.commit("select an empty child of a published base")
                .await
                .unwrap()
        });
        let facts = subject
            .global_sync_status_facts()
            .expect("bulk preflight on the published base");
        assert_eq!(facts.remotes[0].branch, "acme");
        assert_eq!(facts.remotes[0].local_ahead_by, 0);
        assert!(subject
            .is_empty_working_copy_child_of_origin_trunk()
            .unwrap());
    }
}

async fn write_merge(repo: &mut MutableRepo, first: &Commit, second: &Commit) -> Commit {
    let tree = jj_lib::rewrite::merge_commit_trees(repo, &[first.clone(), second.clone()])
        .await
        .expect("merge parent trees");
    repo.new_commit(vec![first.id().clone(), second.id().clone()], tree)
        .set_description("merge upstream into Acme")
        .write()
        .await
        .expect("write merge commit")
}

fn publish(git_dir: &Path, remote: &Path, branch: &str, commit: &Commit) {
    git_in(
        git_dir,
        [
            "push",
            remote.to_str().unwrap(),
            &format!("{}:refs/heads/{branch}", commit.id().hex()),
        ],
    );
}

fn git_in<const N: usize>(git_dir: &Path, args: [&str; N]) -> String {
    run_git(
        ["--git-dir", git_dir.to_str().unwrap()]
            .into_iter()
            .chain(args),
    )
}

fn run_git<'a>(args: impl IntoIterator<Item = &'a str>) -> String {
    let args: Vec<_> = args.into_iter().collect();
    let output = Command::new("git").args(&args).output().expect("run git");
    assert!(
        output.status.success(),
        "git {args:?}: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8(output.stdout).expect("Git produced UTF-8")
}

fn local_head(subject: &JjWorkspace, branch: &str) -> Commit {
    let id = subject
        .local_bookmark_commit_id(branch)
        .expect("resolve local bookmark");
    subject
        .load_commit(&CommitId::try_from_hex(&id).unwrap())
        .unwrap()
}
