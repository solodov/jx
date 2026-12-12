use super::*;
use crate::domain::GitLabStackStatusRow;

#[test]
fn current_change_close_deletes_only_its_published_bookmark_and_can_dismiss() {
    for (host, slug, dismiss) in [
        ("github.com", "owner/project", false),
        ("gitlab.com", "group/team/project", true),
    ] {
        let fixture = TestWorkspace::new_uninitialized_under("repo");
        let remote = fixture.home.join("remote.git");
        let remote = remote.to_str().unwrap();
        let url = format!("https://{host}/{slug}.git");
        let run = |program: &str, args: &[&str]| {
            let out = ProcessCommand::new(program)
                .args(args)
                .current_dir(fixture.path())
                .env("HOME", &fixture.home)
                .env("XDG_CONFIG_HOME", fixture.home.join(".config"))
                .env("GIT_CONFIG_NOSYSTEM", "1")
                .output()
                .unwrap();
            assert!(
                out.status.success(),
                "{program} {args:?}: {}",
                String::from_utf8_lossy(&out.stderr)
            );
            String::from_utf8(out.stdout).unwrap().trim().to_owned()
        };
        run("git", &["init", "--bare", remote]);
        run("git", &["init", "-b", "main"]);
        run("git", &["config", "user.name", "Test"]);
        run("git", &["config", "user.email", "test@example.test"]);
        fixture.write_file("trunk", "base\n");
        run("git", &["add", "trunk"]);
        run("git", &["commit", "-m", "trunk"]);
        run("git", &["switch", "-c", "topic"]);
        fixture.write_file("topic", "change\n");
        run("git", &["add", "topic"]);
        run("git", &["commit", "-m", "topic"]);
        let head = run("git", &["rev-parse", "HEAD"]);
        run("git", &["remote", "add", "origin", &url]);
        run("git", &["remote", "set-url", "--push", "origin", remote]);
        run("git", &["push", "origin", "main", "topic"]);
        run("jj", &["git", "init", "--colocate"]);
        run("jj", &["bookmark", "track", "topic@origin", "main@origin"]);
        run("jj", &["edit", "topic"]);
        let environment = RuntimeEnvironment::new(fixture.path(), fixture.home_environment());
        let repository = RequestRepository {
            host: host.to_owned(),
            slug: slug.to_owned(),
        };
        let mut request = pull_request_choice_record(42, "Topic", "topic", "main", false);
        let request_url = repository.request_url(42);
        request.html_url = Some(request_url.clone());
        let metadata = upsert_stack_metadata_pull_requests(&[request], &StackMetadata::default());
        write_origin_stack_metadata(&fixture.path(), &repository, &metadata).unwrap();
        let services = FakeServices {
            local_bookmark_commit_ids: BTreeMap::from([("topic".to_owned(), head.clone())]),
            retirement_target: Some(domain::RequestRetirement {
                branch: "topic".to_owned(),
                head: head.clone(),
                open: true,
                closed: false,
                merged: false,
                owned: true,
                same_repository: true,
            }),
            ..FakeServices::default()
        };
        let error = run_with_args_and_services(["jx", "stack", "close"], &environment, &services)
            .unwrap_err();
        assert!(error.to_string().contains("Use --yes"), "{error}");
        let error = run_with_args_and_services(
            [
                "jx",
                "stack",
                "close",
                "--yes",
                "--expect-request",
                &repository.request_url(12),
            ],
            &environment,
            &services,
        )
        .unwrap_err();
        assert!(error.to_string().contains("no longer maps"), "{error}");
        assert!(services.retirement_closes.borrow().is_empty());
        assert_eq!(
            run(
                "git",
                &["--git-dir", remote, "rev-parse", "refs/heads/topic"]
            ),
            head
        );

        let mut args = vec!["jx", "stack", "close", "--yes"];
        if dismiss {
            args.push("--dismiss");
            run(
                "git",
                &[
                    "--git-dir",
                    remote,
                    "update-ref",
                    "refs/heads/topic",
                    "refs/heads/main",
                ],
            );
            let failed = run_with_args_and_services(args.clone(), &environment, &services).unwrap();
            assert_eq!(failed.exit_code, 1);
            assert!(
                failed
                    .stdout
                    .contains("Request is closed, but bookmark cleanup did not finish"),
                "{}",
                failed.stdout
            );
            assert_eq!(
                JjWorkspace::load(fixture.path())
                    .unwrap()
                    .local_bookmark_commit_id("topic")
                    .unwrap(),
                head
            );
            let listed =
                run_with_args_and_services(["jx", "stack", "dismissed"], &environment, &services)
                    .unwrap();
            assert!(listed.stdout.is_empty());
            run(
                "git",
                &["--git-dir", remote, "update-ref", "refs/heads/topic", &head],
            );
            services.retirement_closes.borrow_mut().clear();
        }
        let result = run_with_args_and_services(args, &environment, &services).unwrap();
        assert_eq!(result.exit_code, 0, "{}", result.stdout);
        assert_eq!(services.retirement_closes.borrow()[0].number, 42);
        assert_eq!(
            run(
                "git",
                &[
                    "--git-dir",
                    remote,
                    "for-each-ref",
                    "--format=%(refname)",
                    "refs/heads"
                ]
            ),
            "refs/heads/main"
        );
        assert!(JjWorkspace::load(fixture.path())
            .unwrap()
            .local_bookmark_commit_id("topic")
            .is_err());
        assert_eq!(
            run(
                "jj",
                &[
                    "--ignore-working-copy",
                    "log",
                    "--no-graph",
                    "-r",
                    "@",
                    "-T",
                    "commit_id"
                ]
            ),
            head
        );
        assert_eq!(read_stack_metadata(&fixture.path()).unwrap(), metadata);
        let listed =
            run_with_args_and_services(["jx", "stack", "dismissed"], &environment, &services)
                .unwrap();
        assert_eq!(listed.stdout.contains(&request_url), dismiss);
    }
}

#[test]
fn dismiss_hides_completed_rows_and_undismiss_restores_them_without_changing_the_cache() {
    let workspace = TestWorkspace::new();
    workspace
        .write_git_config("[remote \"origin\"]\n url = https://gitlab.com/group/project.git\n");
    let environment = RuntimeEnvironment::new(workspace.path(), workspace.home_environment());
    let repository = RequestRepository {
        host: "gitlab.com".to_owned(),
        slug: "group/project".to_owned(),
    };
    let url = repository.request_url(42);
    let mut saved = pull_request_choice_record(42, "Closed topic", "topic", "main", false);
    saved.html_url = Some(url.clone());
    let metadata = upsert_stack_metadata_pull_requests(&[saved], &StackMetadata::default());
    write_origin_stack_metadata(&workspace.path(), &repository, &metadata).unwrap();
    let row =
        |iid, title: &str, branch: &str, lifecycle, parent: Option<&str>| GitLabStackStatusRow {
            iid,
            title: title.to_owned(),
            branch: branch.to_owned(),
            target_branch: parent.unwrap_or("main").to_owned(),
            url: repository.request_url(iid),
            depth: usize::from(parent.is_some()),
            lifecycle,
            draft: false,
            pipeline_status: None,
            approvals: None,
            reviewers: Vec::new(),
            author: None,
            parent_branch: parent.map(str::to_owned),
            head_oid: None,
            created_at: None,
            merge_status: None,
        };
    let mut services = FakeServices {
        retirement_target: Some(domain::RequestRetirement {
            branch: "topic".to_owned(),
            head: String::new(),
            open: false,
            closed: true,
            merged: false,
            owned: true,
            same_repository: true,
        }),
        gitlab_stack_status_report: Some(GitLabStackStatusReport {
            project: repository.slug.clone(),
            url: repository.https_url(),
            rows: vec![
                row(42, "Closed topic", "topic", "closed", None),
                row(43, "Still open", "child", "open", Some("topic")),
            ],
        }),
        ..FakeServices::default()
    };
    let status = |services: &FakeServices| {
        run_with_args_and_services(["jx", "stack", "status"], &environment, services)
            .unwrap()
            .stdout
    };
    for (lifecycle, merged) in [("closed", false), ("merged", true)] {
        let target = services.retirement_target.as_mut().unwrap();
        target.closed = !merged;
        target.merged = merged;
        services.gitlab_stack_status_report.as_mut().unwrap().rows[0].lifecycle = lifecycle;

        assert!(status(&services).contains("Closed topic"));
        run_with_args_and_services(["jx", "stack", "dismiss", &url], &environment, &services)
            .unwrap();
        let hidden = status(&services);
        assert!(!hidden.contains("Closed topic"));
        assert!(hidden.contains("Still open") && !hidden.contains("└"));

        if !merged {
            services.gitlab_stack_status_report.as_mut().unwrap().rows[0].lifecycle = "open";
            assert!(
                status(&services).contains("Closed topic"),
                "reopened requests are visible"
            );
            services.gitlab_stack_status_report.as_mut().unwrap().rows[0].lifecycle = lifecycle;
        }

        run_with_args_and_services(["jx", "stack", "undismiss", &url], &environment, &services)
            .unwrap();
        assert!(status(&services).contains("Closed topic"));
    }
    let target = services.retirement_target.as_mut().unwrap();
    target.open = true;
    target.closed = false;
    target.merged = false;
    let error =
        run_with_args_and_services(["jx", "stack", "dismiss", &url], &environment, &services)
            .unwrap_err();
    assert!(error.to_string().contains("Only closed or merged"));
    assert!(services.retirement_closes.borrow().is_empty());
    assert_eq!(read_stack_metadata(&workspace.path()).unwrap(), metadata);
}
