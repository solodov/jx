use super::*;
use crate::{
    domain::GitLabStackStatusRow,
    gitlab::{GitLabApproval, GitLabApprovals, GitLabUser},
};

#[test]
fn stack_status_reads_gitlab_metadata_for_current_and_global_views() {
    let workspace = TestWorkspace::new_under("gitlab-work/platform/service");
    workspace.write_home_file(".config/jx/config.toml", GITLAB_LAYOUT_CONFIG);
    workspace.write_home_file(
        ".config/jx/titles.toml",
        r#"
[[repo.rules]]
repo = "example/platform/*"
[repo.rules.stack_status]
review_wait_threshold = "8h"
[[repo.rules.stack_status.title_rewrites]]
pattern = '^Fix service$'
replace = 'ENG-9: Repair service'
"#,
    );
    workspace.write_git_config(
        "[remote \"origin\"]\n    url = git@gitlab.com:example/platform/service.git\n",
    );
    let environment = RuntimeEnvironment::new(workspace.path(), workspace.home_environment());
    let mut personal = report();
    personal.rows[0].created_at =
        Some((chrono::Utc::now() - chrono::Duration::minutes(9 * 60 + 30)).to_rfc3339());
    let services = FakeServices {
        gitlab_stack_status_report: Some(personal),
        ..FakeServices::default()
    };

    for args in [
        ["jx", "stack", "status", "-a"].as_slice(),
        ["jx", "stack", "status"].as_slice(),
    ] {
        let result =
            run_with_args_and_services(args.iter().copied(), &environment, &services).unwrap();
        assert_eq!(result.exit_code, 0);
        assert!(result
            .stdout
            .contains("https://gitlab.com/example/platform/service/-/merge_requests/9"));
        assert!(result.stdout.contains("Chk Rev Lag  Title"));
        assert!(result.stdout.contains("✓   ✓"));
        assert!(result.stdout.contains("ENG-9: Repair service"));
        assert!(!result.stdout.contains("Fix service"));
        assert!(!result.stdout.contains("topic → main"));
        assert!(result
            .stdout
            .lines()
            .any(|line| line.ends_with("Pat, Alice")));
        assert!(!result.stdout.contains("alice-login"));
        assert!(!result.stdout.contains("requires a GitHub origin"));
        assert!(result.stdout.contains(" 10h  ◯"));

        let colored = run_with_args_and_progress(
            args.iter().copied(),
            &environment,
            &services,
            &NoProgress,
            test_prompt_handlers(),
            OutputMode {
                color: true,
                terminal_width: None,
            },
        )
        .unwrap();
        assert!(colored.stdout.contains("\x1b[1m\x1b[31m10h \x1b[0m"));
    }
    assert_eq!(
        *services.gitlab_stack_status_requests.borrow(),
        ["example/platform/service"; 4]
    );
}

#[test]
fn gitlab_personal_view_shows_failed_checks_independently_of_mergeability() {
    let mut personal = report();
    personal.rows[0].pipeline_status = Some("failed".to_owned());
    let entry = GlobalStackStatusEntry::current("/repo".into(), personal.into());

    for color in [false, true] {
        let frame = render_stack_status(
            std::slice::from_ref(&entry),
            color,
            Some(100),
            PullRequestTableLayout::FitTerminal,
            &BTreeMap::new(),
        );
        let line = frame.text.lines().nth(frame.rows[0].line).unwrap();
        if color {
            assert!(line.contains("\x1b[1m\x1b[31mChk\x1b[0m"), "{line:?}");
            assert!(line.contains("\x1b[32m9\x1b[0m"), "{line:?}");
        } else {
            assert!(line.contains("✗   ✓"), "{line:?}");
        }
    }
}

#[test]
fn gitlab_draft_titles_are_cleaned_before_rewrites_even_after_close() {
    let mut personal = report();
    personal.rows[0].title = "Draft: fix: Repair service".to_owned();
    personal.rows[0].lifecycle = "draft";
    personal.rows[0].draft = true;
    let mut closed = personal.rows[0].clone();
    closed.iid = 11;
    closed.branch = "closed".to_owned();
    closed.title = "Draft: fix: Prune workspaces".to_owned();
    closed.lifecycle = "closed";
    personal.rows.push(closed);
    let mut ready = personal.rows[0].clone();
    ready.iid = 10;
    ready.branch = "ready".to_owned();
    ready.title = "Draft: examples for documentation".to_owned();
    ready.lifecycle = "open";
    ready.draft = false;
    personal.rows.push(ready);

    let report = StackStatusReport::from(personal);
    let plain = GlobalStackStatusEntry::current("/repo".into(), report.clone());
    let policy = crate::repository::RepoStackStatusConfig {
        title_rewrites: vec![crate::repository::TitleRewriteConfig {
            pattern: "^fix: ".to_owned(),
            replace: "".to_owned(),
        }],
        ..Default::default()
    };
    let configured =
        GlobalStackStatusEntry::current("/repo".into(), report.with_display_policy(&policy));
    for (entry, layout, open_title, closed_title) in [
        (
            &plain,
            PullRequestTableLayout::Flow,
            "fix: Repair service",
            "fix: Prune workspaces",
        ),
        (
            &configured,
            PullRequestTableLayout::FitTerminal,
            "Repair service",
            "Prune workspaces",
        ),
    ] {
        let frame = render_stack_status(
            std::slice::from_ref(entry),
            false,
            Some(100),
            layout,
            &BTreeMap::new(),
        );
        assert!(
            frame.text.contains(&format!("◌ {open_title}")),
            "{}",
            frame.text
        );
        assert!(
            frame.text.contains(&format!("⊖ {closed_title}")),
            "{}",
            frame.text
        );
        assert!(frame.text.contains("Draft: examples for documentation"));
        assert_eq!(
            frame
                .rows
                .iter()
                .find(|row| row.target.pr_number == 9)
                .unwrap()
                .target
                .title,
            "Draft: fix: Repair service"
        );
    }

    let json: serde_json::Value =
        serde_json::from_str(&render_stack_status_json(&[configured])).unwrap();
    let rows = json["repositories"][0]["mergeRequests"].as_array().unwrap();
    for (iid, title, lifecycle) in [
        (9, "Draft: fix: Repair service", "draft"),
        (11, "Draft: fix: Prune workspaces", "closed"),
    ] {
        let row = rows.iter().find(|row| row["iid"] == iid).unwrap();
        assert_eq!(row["title"], title);
        assert_eq!(row["lifecycle"], lifecycle);
        assert!(row.get("draft").is_none());
    }
}

#[test]
fn gitlab_all_author_view_adds_from_and_preserves_status_cells() {
    const RAW_TITLE: &str = "fix(hchb): ENG-18539 display HCHB failure reasons";
    const DISPLAY_TITLE: &str = "ENG-18539: display HCHB failure reasons";
    let policy = crate::repository::RepoStackStatusConfig {
        title_rewrites: vec![crate::repository::TitleRewriteConfig {
            pattern: r"^fix\([^)]+\): ([A-Z]+-[0-9]+) (.+)$".to_owned(),
            replace: "$1: $2".to_owned(),
        }],
        review_wait_threshold_seconds: Some(8 * 60 * 60),
        ..Default::default()
    };
    let mut personal = report();
    let created_at = (chrono::Utc::now() - chrono::Duration::hours(11 * 24 + 12)).to_rfc3339();
    personal.rows[0].title = RAW_TITLE.to_owned();
    personal.rows[0].created_at = Some(created_at.clone());
    personal.rows[0].head_oid = Some("verified-head".to_owned());
    personal.rows[0].author = Some(GitLabUser {
        username: "bob-login".to_owned(),
        name: Some("Bob Example".to_owned()),
    });
    let remote = serde_json::from_value(serde_json::json!({
        "iid": "9",
        "title": RAW_TITLE,
        "createdAt": created_at,
        "diffHeadSha": "verified-head",
        "sourceBranch": "topic",
        "targetBranch": "main",
        "draft": false,
        "sourceProject": { "fullPath": "example/platform/service" },
        "author": { "username": "bob-login", "name": "Bob Example" },
        "headPipeline": { "status": "SUCCESS" },
        "detailedMergeStatus": "MERGEABLE",
        "approved": true,
        "approvalsRequired": 1,
        "reviewers": { "nodes": [
            { "username": "pat-login", "name": "Pat Reviewer" },
            { "username": "alice-login", "name": "Alice Reviewer" }
        ] },
        "approvedBy": { "nodes": [{ "username": "alice-login", "name": "Alice Reviewer" }] }
    }))
    .unwrap();
    let row = StackStatusRow::gitlab_open(remote, &personal.project, &personal.url);
    let everyone = StackStatusReport::open_requests(
        RequestKind::Merge,
        RequestRepository {
            host: "gitlab.com".to_owned(),
            slug: personal.project.clone(),
        },
        vec![row],
    );
    let mine = GlobalStackStatusEntry::current(
        "/repo".into(),
        StackStatusReport::from(personal).with_display_policy(&policy),
    );
    let everyone =
        GlobalStackStatusEntry::current("/repo".into(), everyone.with_display_policy(&policy));
    for (entry, field) in [(&mine, "mergeRequests"), (&everyone, "requests")] {
        let json: serde_json::Value =
            serde_json::from_str(&render_stack_status_json(std::slice::from_ref(entry))).unwrap();
        let request = &json["repositories"][0][field][0];
        assert_eq!(request["title"], RAW_TITLE);
        assert!(request.get("createdAt").is_none());
    }
    for (color, width) in [(false, 100), (true, 65), (true, 100)] {
        let render = |entry| {
            render_stack_status(
                std::slice::from_ref(entry),
                color,
                Some(width),
                PullRequestTableLayout::FitTerminal,
                &BTreeMap::new(),
            )
        };
        let mine = render(&mine);
        let everyone = render(&everyone);
        assert!(!mine.text.contains("From"));
        assert!(!mine.text.contains("Bob"));
        assert_eq!(everyone.text.contains("From"), !color);
        assert!(everyone.text.contains(if color {
            "Bob\x1b[0m        "
        } else {
            "Bob        ✓"
        }));
        assert_eq!(
            mine.rows[0].target.scope,
            crate::repository::PrActionScope::Mine
        );
        let mut target = mine.rows[0].target.clone();
        target.scope = crate::repository::PrActionScope::Everyone;
        assert_eq!(target, everyone.rows[0].target);
        assert_eq!(
            everyone.rows[0].target.head_oid.as_deref(),
            Some("verified-head")
        );
        for frame in [mine, everyone] {
            let lag = if color {
                "\x1b[1m\x1b[31m12d \x1b[0m"
            } else {
                " 12d  ◯"
            };
            assert!(frame.text.contains(lag));
            assert!(!frame.text.contains("~12d"));
            assert!(frame.text.contains("ENG-18539: display HCHB"));
            assert!(!frame.text.contains("fix(hchb):"));
            if width == 100 {
                assert!(frame.text.contains(DISPLAY_TITLE));
                assert!(frame
                    .text
                    .lines()
                    .nth(frame.rows[0].line)
                    .unwrap()
                    .contains("Alice"));
            }
            assert_eq!(frame.rows[0].target.title, RAW_TITLE);
        }
    }
}

#[test]
fn gitlab_open_age_aligns_with_missing_ages() {
    let mut personal = report();
    let mut missing = personal.rows[0].clone();
    missing.iid = 10;
    missing.branch = "missing-timestamp".to_owned();
    missing.title = "No creation timestamp".to_owned();
    missing.created_at = Some("invalid timestamp".to_owned());
    personal.rows[0].created_at =
        Some((chrono::Utc::now() - chrono::Duration::hours(119 * 24 + 12)).to_rfc3339());
    personal.rows.push(missing);
    let mut report = StackStatusReport::from(personal);
    report.wait_threshold_seconds = Some(60);
    let entry = GlobalStackStatusEntry::current("/repo".into(), report);
    for color in [false, true] {
        let frame = render_stack_status(
            std::slice::from_ref(&entry),
            color,
            Some(100),
            PullRequestTableLayout::FitTerminal,
            &BTreeMap::new(),
        );
        let mut rows = frame
            .rows
            .iter()
            .map(|row| frame.text.lines().nth(row.line).unwrap());
        let known = rows.next().unwrap();
        let missing = rows.next().unwrap();
        let known_lag = if color {
            "\x1b[1m\x1b[31m120d\x1b[0m"
        } else {
            " 120d ◯"
        };
        assert!(known.contains(known_lag), "{known:?}");
        assert!(missing.contains(" —    ◯"), "{missing:?}");
        let title_column = |line: &str| rendered_visible_width(line.split_once('◯').unwrap().0);
        assert_eq!(title_column(known), title_column(missing));
    }
}

#[test]
fn stack_status_json_identifies_gitlab_without_github_pull_request_fields() {
    let entry = GlobalStackStatusEntry::current("/workspace/service".into(), report().into());
    let output = render_stack_status_json(&[entry]);
    let json: serde_json::Value = serde_json::from_str(&output).unwrap();
    let repo = &json["repositories"][0];
    assert_eq!(repo["provider"], "gitlab");
    assert_eq!(repo["repository"], "example/platform/service");
    assert!(repo.get("pullRequests").is_none());
    let mr = &repo["mergeRequests"][0];
    assert_eq!(mr["iid"], 9);
    assert_eq!(mr["branch"], "topic");
    assert_eq!(mr["targetBranch"], "main");
    assert_eq!(mr["pipelineStatus"], "success");
    assert_eq!(mr["approvals"]["approved"], true);
    assert!(mr["approvals"].get("approvedBy").is_none());
    assert!(mr.get("reviewers").is_none());
}

#[test]
fn global_stack_status_preserves_github_rows_alongside_gitlab() {
    let gitlab = GlobalStackStatusEntry::current("/workspace/service".into(), report().into());
    let github = GlobalStackStatusEntry {
        key: Some("github-checkout".to_owned()),
        root: "/workspace/github-checkout".into(),
        display_root: "~/github-checkout".to_owned(),
        repository: Some(GitHubRepository {
            owner: "example".to_owned(),
            name: "github-checkout".to_owned(),
        }),
        result: Err("existing GitHub error".to_owned()),
        local_aliases: BTreeMap::new(),
    };
    let frame = render_stack_status(
        &[github, gitlab],
        false,
        None,
        PullRequestTableLayout::Flow,
        &BTreeMap::new(),
    );

    assert!(frame
        .text
        .contains("https://github.com/example/github-checkout"));
    assert!(frame.text.contains("existing GitHub error"));
    assert!(frame
        .text
        .contains("https://gitlab.com/example/platform/service/-/merge_requests/9"));
}

fn report() -> GitLabStackStatusReport {
    GitLabStackStatusReport {
        project: "example/platform/service".to_owned(),
        url: "https://gitlab.com/example/platform/service".to_owned(),
        rows: vec![GitLabStackStatusRow {
            iid: 9,
            title: "Fix service".to_owned(),
            branch: "topic".to_owned(),
            target_branch: "main".to_owned(),
            url: "https://gitlab.com/example/platform/service/-/merge_requests/9".to_owned(),
            depth: 0,
            lifecycle: "open",
            draft: false,
            pipeline_status: Some("success".to_owned()),
            approvals: Some(GitLabApprovals {
                approved: Some(true),
                approvals_required: Some(1),
                approvals_left: Some(0),
                approved_by: vec![GitLabApproval {
                    user: GitLabUser {
                        username: "alice-login".to_owned(),
                        name: Some("Alice Reviewer".to_owned()),
                    },
                }],
            }),
            reviewers: vec![
                GitLabUser {
                    username: "pat-login".to_owned(),
                    name: Some("Pat Reviewer".to_owned()),
                },
                GitLabUser {
                    username: "alice-login".to_owned(),
                    name: Some("Alice Reviewer".to_owned()),
                },
            ],
            merge_status: Some("mergeable".to_owned()),
            author: None,
            parent_branch: None,
            head_oid: None,
            created_at: None,
        }],
    }
}
