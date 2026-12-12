use super::*;
use crate::domain::{GitLabStackStatusRow, RepositorySummary};
use crate::gitlab::GitLabApprovals;

#[test]
fn failed_repository_entries_reject_both_partial_and_wholly_failed_refreshes() {
    for partial in [false, true] {
        let mut entries = vec![
            GlobalStackStatusEntry {
                key: Some("offline".to_owned()),
                root: PathBuf::from("/offline"),
                display_root: "~/offline".to_owned(),
                repository: Some(
                    GitHubRepository::parse("https://github.com/owner/offline").unwrap(),
                ),
                result: Err("network down\nrequest details".to_owned()),
                local_aliases: BTreeMap::new(),
            },
            GlobalStackStatusEntry {
                key: Some("missing-checkout".to_owned()),
                root: PathBuf::from("/missing"),
                display_root: "~/missing".to_owned(),
                repository: None,
                result: Err("cannot open checkout".to_owned()),
                local_aliases: BTreeMap::new(),
            },
        ];
        if partial {
            entries.push(healthy_entry());
        }
        let loaded = LoadedGlobalStackStatusView {
            entries: entries.clone(),
            display_names: BTreeMap::new(),
        };
        let error = snapshot(loaded, None)
            .err()
            .expect("failed refresh must not produce a snapshot")
            .to_string();
        assert!(error.contains("2 repository refreshes failed"));
        assert!(error.contains("owner/offline (~/offline): network down\nrequest details"));
        assert!(error.contains("missing-checkout (~/missing): cannot open checkout"));

        // One-shot output still includes per-repository errors and any successful rows.
        let text = render_stack_status(
            &entries,
            false,
            None,
            PullRequestTableLayout::Flow,
            &BTreeMap::new(),
        )
        .text;
        assert!(text.contains("error: network down"));
        assert!(text.contains("error: cannot open checkout"));
        assert_eq!(text.contains("owner/healthy"), partial);
        let json = render_stack_status_json(&entries);
        assert!(json.contains("network down"));
        assert!(json.contains("cannot open checkout"));
    }
}

#[test]
fn healthy_and_empty_results_can_still_replace_the_dashboard() {
    for entries in [vec![healthy_entry()], Vec::new()] {
        let empty = entries.is_empty();
        let loaded = LoadedGlobalStackStatusView {
            entries,
            display_names: BTreeMap::new(),
        };
        let snapshot = snapshot(loaded, None).unwrap();
        let frame = snapshot
            .render(DashboardRenderOptions {
                color: false,
                terminal_width: Some(80),
            })
            .unwrap();
        assert_eq!(frame.text.is_empty(), empty);
        if !empty {
            assert!(frame.text.contains("owner/healthy"));
        }
    }
}

#[test]
fn one_shot_and_dashboard_share_the_mixed_provider_table() {
    let entries = vec![healthy_entry(), gitlab_entry()];
    let snapshot = snapshot(
        LoadedGlobalStackStatusView {
            entries: entries.clone(),
            display_names: BTreeMap::new(),
        },
        None,
    )
    .unwrap();
    for color in [false, true] {
        for terminal_width in [Some(96), Some(54)] {
            let frame = snapshot
                .render(DashboardRenderOptions {
                    color,
                    terminal_width,
                })
                .unwrap();
            let plain = render_stack_status_output(
                &entries,
                StackStatusOutputOptions {
                    color,
                    terminal_width,
                    format: StackStatusFormat::Human,
                },
                &BTreeMap::new(),
            )
            .unwrap();
            assert_eq!(frame.text, plain);
            assert_eq!(frame.rows.len(), 3);
            assert_eq!(frame.repository_headings, [0, frame.rows[0].line + 2]);
            let pr = &frame.rows[0].target;
            let mr = &frame.rows[1].target;
            assert_eq!(pr.pr_number, mr.pr_number);
            assert_ne!(pr.key(), mr.key());
            assert_eq!(mr.repository.host, "gitlab.com");
            assert_eq!(mr.branch, "root");
            let line = frame.text.lines().nth(frame.rows[2].line).unwrap();
            assert!(line.contains("└ ◌"), "{line:?}");
            assert!(line.contains("https://gitlab.com/owner/healthy/-/merge_requests/13"));
            assert!(rendered_visible_width(line) <= terminal_width.unwrap());
        }
    }
}

#[test]
fn a_local_dismissal_rebuilds_a_loaded_dashboard_without_replacing_its_remote_snapshot() {
    let dir = tempfile::tempdir().unwrap();
    let environment = RuntimeEnvironment::new(
        dir.path().to_path_buf(),
        [("HOME".to_owned(), dir.path().to_str().unwrap().to_owned())],
    );
    let mut gitlab = gitlab_entry();
    gitlab
        .result
        .as_mut()
        .unwrap()
        .rows
        .iter_mut()
        .find(|row| row.value.request.as_ref().unwrap().number == 12)
        .unwrap()
        .value
        .lifecycle = RequestLifecycle::Closed;
    let snapshot = snapshot(
        LoadedGlobalStackStatusView {
            entries: vec![healthy_entry(), gitlab],
            display_names: BTreeMap::new(),
        },
        Some(environment.clone()),
    )
    .unwrap();
    let options = || DashboardRenderOptions {
        color: false,
        terminal_width: Some(96),
    };
    let before = snapshot.render(options()).unwrap();
    assert_eq!(before.rows.len(), 3);
    let key = before.rows[1].target.key();

    dismissals::set(&environment, &key, true).unwrap();
    let after = snapshot.render(options()).unwrap();
    assert_eq!(after.rows.len(), 2);
    assert_eq!(after.rows[0].target.repository.host, "github.com");
    assert_eq!(after.rows[1].target.pr_number, 13);
    assert!(!after.text.contains("└"));
}

fn gitlab_entry() -> GlobalStackStatusEntry {
    let url = "https://gitlab.com/owner/healthy";
    let row = |iid, depth, lifecycle, branch: &str, target_branch: &str| GitLabStackStatusRow {
        iid,
        title: "A merge request with a long title to exercise terminal width fitting".to_owned(),
        branch: branch.to_owned(),
        target_branch: target_branch.to_owned(),
        url: format!("{url}/-/merge_requests/{iid}"),
        depth,
        lifecycle,
        draft: lifecycle == "draft",
        pipeline_status: Some("success".to_owned()),
        approvals: Some(GitLabApprovals {
            approved: Some(true),
            approvals_required: Some(1),
            approvals_left: Some(0),
            approved_by: Vec::new(),
        }),
        reviewers: Vec::new(),
        merge_status: Some("mergeable".to_owned()),
        author: None,
        parent_branch: (depth > 0).then(|| target_branch.to_owned()),
        head_oid: None,
        created_at: None,
    };
    GlobalStackStatusEntry::current(
        "/gitlab".into(),
        GitLabStackStatusReport {
            project: "owner/healthy".to_owned(),
            url: url.to_owned(),
            rows: vec![
                row(12, 0, "open", "root", "main"),
                row(13, 1, "draft", "child", "root"),
            ],
        }
        .into(),
    )
}

fn healthy_entry() -> GlobalStackStatusEntry {
    GlobalStackStatusEntry::current(
        PathBuf::from("/healthy"),
        PullRequestStackStatusReport {
            repository: RepositorySummary {
                origin_name: "origin",
                origin_url: "https://github.com/owner/healthy".to_owned(),
                github_slug: "owner/healthy".to_owned(),
                github_url: "https://github.com/owner/healthy".to_owned(),
                token_source: "test".to_owned(),
                config: "test",
                default_reviewers: String::new(),
            },
            snapshot: PullRequestStackSnapshot::from_metadata(
                &StackMetadata {
                    nodes: vec![StackMetadataNode {
                        branch: "topic".to_owned(),
                        base_branch: "main".to_owned(),
                        parent_branch: None,
                        pull_request: Some(12),
                        parent_pull_request: None,
                        title: "A GitHub pull request with a long title for width fitting"
                            .to_owned(),
                        url: None,
                        draft: false,
                        merged: false,
                        work_ids: Vec::new(),
                        fixes_work_ids: Vec::new(),
                    }],
                    ..StackMetadata::default()
                },
                &[],
                &[],
                PullRequestStackSelection::default(),
            ),
            statuses: BTreeMap::new(),
            trunk: None,
            review_wait_threshold_seconds: None,
        }
        .into(),
    )
}
