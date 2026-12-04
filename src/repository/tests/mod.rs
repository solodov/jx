use super::*;
use crate::github::{
    AuthenticatedUser, PullRequestAutoMergeStatus, PullRequestCheckStatus, PullRequestMergeStatus,
    PullRequestReviewActivity, PullRequestReviewRequest, PullRequestReviewRequests,
    PullRequestReviewStatus, PullRequestReviewerMention, PullRequestReviewerResponse,
    PullRequestStatusRecord, PullRequestTimelineEvent, PullRequestTimelineEventKind,
    ReviewerSelection,
};
use jj_lib::{
    config::StackedConfig,
    default_backend_factories::{default_backend_factories, default_working_copy_factories},
    git,
    ref_name::{RemoteName, WorkspaceName},
    settings::UserSettings,
    workspace::{DefaultWorkspaceLoaderFactory, Workspace, WorkspaceLoaderFactory as _},
};
use std::sync::atomic::{AtomicU64, Ordering};

mod dashboard_keys;
mod layout_discovery;
mod pr_actions;
mod review;

static NEXT_TEST_ID: AtomicU64 = AtomicU64::new(0);

#[test]
fn pull_request_store_path_uses_operator_state_home() {
    // Verifies: the shared PR store lives under the operator's XDG state directory.
    let workspace = TestWorkspace::new();
    let state_home = workspace.path().join("state");
    let environment = RuntimeEnvironment::new(
        workspace.path(),
        [(
            "XDG_STATE_HOME".to_owned(),
            state_home.display().to_string(),
        )],
    );

    let file = pull_request_store_file(&environment).expect("store file resolves");

    assert_eq!(file, state_home.join("jx").join(PULL_REQUEST_STORE_FILE));
}

#[test]
fn pull_request_store_migrates_documented_history_schema() {
    // Verifies: opening the store creates the shared PR snapshot/history/action schema.
    let workspace = TestWorkspace::new();
    let environment = RuntimeEnvironment::new(workspace.path(), workspace.home_environment());

    let store = PullRequestStore::open(&environment).expect("store opens");

    assert!(store
        .path()
        .ends_with(Path::new(".local/state/jx/pull-request-store.sqlite")));
    let history_schema = scalar_string(
        store.connection(),
        "SELECT sql FROM sqlite_master WHERE type = 'table' AND name = 'pull_request_history'",
    );
    assert!(history_schema.contains("-- Local history row id."));
    assert!(history_schema.contains(
        "snapshot_id INTEGER NOT NULL REFERENCES pull_request_snapshots(id) ON DELETE CASCADE"
    ));
    assert!(history_schema.contains("changed_at_unix INTEGER NOT NULL"));
    assert_eq!(store.schema_version().expect("schema version loads"), 3);
    assert_eq!(
        scalar_i64(
            store.connection(),
            "SELECT COUNT(*) FROM schema_migrations WHERE version = 3",
        ),
        1
    );
    assert!(pull_request_store_schema_sql()
        .contains("-- Local operator or automation actions tied to a PR."));
    assert!(pull_request_store_schema_sql()
        .contains("-- Refresh/dedup guard from GitHub's updatedAt timestamp."));
    assert!(pull_request_store_schema_sql()
        .contains("-- One captured review-inbox candidate set for the authenticated viewer."));
}

#[test]
fn pull_request_store_records_and_loads_review_inbox_snapshots() {
    // Verifies: cached review commands can recover the last viewer-scoped PR candidate set.
    let workspace = TestWorkspace::new();
    let environment = RuntimeEnvironment::new(workspace.path(), workspace.home_environment());
    let store = PullRequestStore::open(&environment).expect("store opens");
    let alpha = GitHubRepository {
        owner: "example-owner".to_owned(),
        name: "api-alpha".to_owned(),
    };
    let beta = GitHubRepository {
        owner: "example-owner".to_owned(),
        name: "api-beta".to_owned(),
    };

    store
        .record_review_inbox_snapshot(&PullRequestReviewRequests {
            viewer: AuthenticatedUser {
                login: "example-reviewer".to_owned(),
            },
            requests: vec![PullRequestReviewRequest {
                repository: alpha.clone(),
                number: 12,
            }],
        })
        .expect("first review inbox records");
    store
        .record_review_inbox_snapshot(&PullRequestReviewRequests {
            viewer: AuthenticatedUser {
                login: "example-reviewer".to_owned(),
            },
            requests: vec![
                PullRequestReviewRequest {
                    repository: beta.clone(),
                    number: 44,
                },
                PullRequestReviewRequest {
                    repository: alpha.clone(),
                    number: 12,
                },
                PullRequestReviewRequest {
                    repository: alpha.clone(),
                    number: 12,
                },
            ],
        })
        .expect("latest review inbox records");

    let cached = store
        .latest_review_inbox_snapshot()
        .expect("review inbox loads")
        .expect("cached inbox exists");

    assert_eq!(cached.viewer, "example-reviewer");
    assert!(cached.observed_at_unix > 0);
    assert_eq!(
        cached.requests,
        vec![
            PullRequestReviewRequest {
                repository: alpha,
                number: 12,
            },
            PullRequestReviewRequest {
                repository: beta,
                number: 44,
            },
        ]
    );
    assert_eq!(
        scalar_i64(
            store.connection(),
            "SELECT COUNT(*) FROM review_inbox_snapshots"
        ),
        2
    );
}

#[test]
fn pull_request_store_records_and_loads_latest_snapshots() {
    // Verifies: fetched PR records round-trip through the shared snapshot store.
    let workspace = TestWorkspace::new();
    let environment = RuntimeEnvironment::new(workspace.path(), workspace.home_environment());
    let store = PullRequestStore::open(&environment).expect("store opens");
    let repository = GitHubRepository {
        owner: "example-owner".to_owned(),
        name: "api-alpha".to_owned(),
    };
    let mut first = pull_request_status_record(12, "Initial title");
    let second = pull_request_status_record(12, "Updated title");

    store
        .record_pull_request_snapshots(&repository, &[first.clone()])
        .expect("first snapshot records");
    first.title = "Mutating caller data does not affect stored snapshot".to_owned();
    store
        .record_pull_request_snapshots(&repository, std::slice::from_ref(&second))
        .expect("second snapshot records");
    let loaded = store
        .latest_pull_request_snapshots(&repository, &[12])
        .expect("latest snapshot loads");

    assert_eq!(loaded, [second]);
    assert_eq!(
        scalar_i64(store.connection(), "SELECT COUNT(*) FROM repositories"),
        1
    );
    assert_eq!(
        scalar_i64(store.connection(), "SELECT COUNT(*) FROM pull_requests"),
        1
    );
    assert_eq!(
        scalar_i64(
            store.connection(),
            "SELECT COUNT(*) FROM pull_request_snapshots",
        ),
        2
    );
}

#[test]
fn pull_request_store_reobserves_a_prior_payload_after_migrating_the_old_unique_index() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join(PULL_REQUEST_STORE_FILE);
    let repository = GitHubRepository::parse("https://github.com/example-owner/api-alpha").unwrap();
    let mut first = pull_request_status_record(12, "Review cycle");
    first.latest_commit_oid = Some("first-head".to_owned());
    let mut second = first.clone();
    second.latest_commit_oid = Some("second-head".to_owned());
    {
        let store = PullRequestStore::open_at(&path).unwrap();
        store.connection().execute_batch(
            "DELETE FROM schema_migrations WHERE version = 3;
             INSERT INTO schema_migrations (version, applied_at_unix) VALUES (2, 0);
             CREATE UNIQUE INDEX idx_snapshots_pr_payload ON pull_request_snapshots(pr_id, payload_hash);",
        ).unwrap();
        store
            .record_pull_request_snapshots(&repository, &[first.clone(), second])
            .unwrap();
    }
    let store = PullRequestStore::open_at(&path).unwrap();
    store
        .record_pull_request_snapshots(&repository, &[first.clone(), first.clone()])
        .unwrap();
    assert_eq!(store.schema_version().unwrap(), 3);
    assert_eq!(
        store
            .latest_pull_request_snapshots(&repository, &[12])
            .unwrap(),
        [first]
    );
    assert_eq!(
        scalar_i64(
            store.connection(),
            "SELECT COUNT(*) FROM pull_request_snapshots"
        ),
        3
    );
    assert_eq!(history_count(&store, "head_changed"), 2);
    assert_eq!(
        history_latest_new_json(&store, "head_changed"),
        r#"{"headOid":"first-head"}"#,
    );
}

#[test]
fn pull_request_store_records_snapshot_freshness_metadata() {
    // Verifies: GitHub updatedAt guards are stored beside payload hashes for refresh planning.
    let workspace = TestWorkspace::new();
    let environment = RuntimeEnvironment::new(workspace.path(), workspace.home_environment());
    let store = PullRequestStore::open(&environment).expect("store opens");
    let repository = GitHubRepository {
        owner: "example-owner".to_owned(),
        name: "api-alpha".to_owned(),
    };
    let status = pull_request_status_record(12, "Initial title");

    store
        .record_pull_request_snapshots_with_updates(
            &repository,
            &[status],
            &BTreeMap::from([(12, 1_767_225_600)]),
        )
        .expect("snapshot records");
    let metadata = store
        .latest_pull_request_snapshot_metadata(&repository, &[12])
        .expect("metadata loads");

    assert_eq!(metadata.len(), 1);
    assert_eq!(metadata[0].number, 12);
    assert_eq!(
        metadata[0].schema_version,
        PULL_REQUEST_SNAPSHOT_SCHEMA_VERSION
    );
    assert_eq!(metadata[0].github_updated_at_unix, Some(1_767_225_600));
    assert!(!metadata[0].payload_hash.is_empty());

    store
        .record_pull_request_snapshots_with_updates(
            &repository,
            &[pull_request_status_record(12, "Initial title")],
            &BTreeMap::from([(12, 1_767_312_000)]),
        )
        .expect("duplicate snapshot refreshes metadata");
    let metadata = store
        .latest_pull_request_snapshot_metadata(&repository, &[12])
        .expect("metadata reloads");
    assert_eq!(metadata[0].github_updated_at_unix, Some(1_767_312_000));
    assert_eq!(
        scalar_i64(
            store.connection(),
            "SELECT COUNT(*) FROM pull_request_snapshots",
        ),
        1
    );
}

#[test]
fn pull_request_store_loads_action_only_timeline() {
    // Verifies: visibility debugging can show local actions even before a snapshot exists.
    let workspace = TestWorkspace::new();
    let environment = RuntimeEnvironment::new(workspace.path(), workspace.home_environment());
    let store = PullRequestStore::open(&environment).expect("store opens");
    let repository = GitHubRepository {
        owner: "example-owner".to_owned(),
        name: "api-alpha".to_owned(),
    };

    store
        .record_pull_request_action(
            &repository,
            12,
            "dismiss",
            "manual",
            Some("manual"),
            serde_json::json!({ "selector": "api-alpha#12" }),
        )
        .expect("action records");
    let identities = store
        .stored_pull_request_identities()
        .expect("stored identities load");
    let timeline = store
        .stored_pull_request_timeline(&repository, 12)
        .expect("timeline loads")
        .expect("stored PR exists");

    assert_eq!(identities.len(), 1);
    assert_eq!(identities[0].repository, repository);
    assert_eq!(identities[0].number, 12);
    assert_eq!(timeline.status, None);
    assert_eq!(timeline.history, []);
    assert_eq!(timeline.actions.len(), 1);
    assert_eq!(timeline.actions[0].action, "dismiss");
}

#[test]
fn pull_request_store_derives_history_from_snapshots() {
    // Verifies: snapshot changes become compact PR history rows for later decisions.
    let workspace = TestWorkspace::new();
    let environment = RuntimeEnvironment::new(workspace.path(), workspace.home_environment());
    let store = PullRequestStore::open(&environment).expect("store opens");
    let repository = GitHubRepository {
        owner: "example-owner".to_owned(),
        name: "api-alpha".to_owned(),
    };
    let mut first = pull_request_status_record(12, "Review history");
    first.requested_reviewers = ReviewerSelection::new(["reviewer-a"], Vec::<String>::new());
    first.timeline_events = vec![PullRequestTimelineEvent {
        kind: PullRequestTimelineEventKind::ReviewRequested,
        created_at: "2026-01-01T12:15:00Z".to_owned(),
        reviewer: Some("reviewer-a".to_owned()),
    }];
    first.approved_reviewers = vec!["reviewer-a".to_owned()];
    first.review_activity = vec![PullRequestReviewActivity {
        reviewer: "reviewer-a".to_owned(),
        reviewed_at: "2026-01-01T12:30:00Z".to_owned(),
    }];
    let mut second = first.clone();
    second.latest_commit_oid = Some("commit-new".to_owned());
    second.approved_reviewers = Vec::new();
    second.dismissed_reviewers = vec!["reviewer-a".to_owned()];
    second.review_activity = vec![PullRequestReviewActivity {
        reviewer: "reviewer-a".to_owned(),
        reviewed_at: "2026-01-01T13:00:00Z".to_owned(),
    }];
    second.reviewer_responses = vec![PullRequestReviewerResponse {
        reviewer: "reviewer-a".to_owned(),
        responded_at: "2026-01-01T13:05:00Z".to_owned(),
        body_text: "Updated this".to_owned(),
    }];
    second.reviewer_mentions = vec![PullRequestReviewerMention {
        reviewer: "reviewer-a".to_owned(),
        mentioned_at: "2026-01-01T13:06:00Z".to_owned(),
    }];

    store
        .record_pull_request_snapshots(&repository, &[first.clone()])
        .expect("first snapshot records");
    store
        .record_pull_request_snapshots(&repository, &[first])
        .expect("duplicate snapshot is ignored");
    store
        .record_pull_request_snapshots(&repository, &[second])
        .expect("second snapshot records");

    assert_eq!(history_count(&store, "first_seen"), 1);
    assert_eq!(history_count(&store, "reviewer_requested"), 1);
    assert_eq!(history_count(&store, "head_changed"), 1);
    assert_eq!(history_count(&store, "review_state_changed"), 2);
    assert_eq!(history_count(&store, "author_response"), 1);
    assert_eq!(history_count(&store, "reviewer_mentioned"), 1);
    assert_eq!(
        history_changed_at(&store, "reviewer_requested"),
        1_767_269_700
    );
    assert!(
        history_latest_new_json(&store, "review_state_changed").contains(r#""state":"dismissed""#)
    );
    let pr_id = scalar_i64(
        store.connection(),
        "SELECT id FROM pull_requests WHERE number = 12",
    );
    store
        .connection()
        .execute(
            "INSERT INTO pull_request_actions
             (pr_id, action, source, reason, changed_at_unix, details_json)
             VALUES (?1, 'dismiss', 'manual', 'manual', ?2, '{\"selector\":\"12\"}')",
            rusqlite::params![pr_id, 1_767_273_000_i64],
        )
        .expect("insert local action");

    let loaded = store
        .latest_pull_requests_with_history(&repository, &[12])
        .expect("PR with history loads");

    assert_eq!(loaded[0].status.title, "Review history");
    assert_eq!(loaded[0].history.len(), 7);
    assert_eq!(loaded[0].actions[0].action, "dismiss");
    assert_eq!(loaded[0].actions[0].details_json["selector"], "12");
}

#[test]
fn discovers_fixed_origin_github_context() {
    // Verifies: Repository discovery loads fixed-origin GitHub context.
    let workspace = TestWorkspace::new();
    workspace.write_git_config(
        r#"
[remote "origin"]
    url = https://github.com/example-owner/example-repo.git
"#,
    );
    workspace.write_file(
        ".jx/config.toml",
        r#"
[repo]
reviewers = []
"#,
    );
    let environment = RuntimeEnvironment::new(
        workspace.path(),
        [("JX_GITHUB_TOKEN".to_owned(), "placeholder-token".to_owned())],
    );

    let context = RepositoryContext::discover(&environment).expect("context discovers");

    assert_eq!(context.workspace_root, workspace.path());
    assert_eq!(context.repository_root, workspace.path());
    assert_eq!(context.origin.name, ORIGIN_REMOTE_NAME);
    assert_eq!(context.origin.github.owner, "example-owner");
    assert_eq!(context.origin.github.name, "example-repo");
    assert_eq!(context.github_remotes.len(), 1);
    assert_eq!(context.github_remotes[0].name, "origin");
    assert_eq!(
        context.github_remotes[0].github.https_url(),
        "https://github.com/example-owner/example-repo"
    );
    assert_eq!(
        context.token_source,
        TokenSource::Environment("JX_GITHUB_TOKEN")
    );
    assert_eq!(
        context.config.paths,
        vec![workspace.path().join(".jx/config.toml")]
    );
    assert!(context.config.repo.base.reviewers.is_empty());
}

#[test]
fn discovers_all_configured_github_remotes() {
    // Verifies: Status context can report every configured GitHub remote.
    let workspace = TestWorkspace::new();
    workspace.write_git_config(
        r#"
[remote "origin"]
    url = ssh://git@github.com/example-owner/example-repo.git
[remote "upstream"]
    url = https://github.com/upstream-owner/example-repo.git
[remote "backup"]
    url = https://example.invalid/upstream-owner/example-repo.git
"#,
    );
    let environment = RuntimeEnvironment::new(workspace.path(), []);

    let context = RepositoryContext::discover(&environment).expect("context discovers");

    assert_eq!(
        context
            .github_remotes
            .iter()
            .map(|remote| (remote.name.as_str(), remote.github.slug()))
            .collect::<Vec<_>>(),
        vec![
            ("origin", "example-owner/example-repo".to_owned()),
            ("upstream", "upstream-owner/example-repo".to_owned()),
        ]
    );
}

#[test]
fn workspace_metadata_missing_file_returns_default() {
    // Verifies: Workspace metadata is optional for existing workspaces.
    let workspace = TestWorkspace::new();

    let metadata = read_workspace_metadata(&workspace.path()).expect("metadata reads");

    assert_eq!(metadata, WorkspaceMetadata::default());
}

#[test]
fn workspace_metadata_write_creates_ignored_state_file() {
    // Verifies: Workspace metadata stays local without ignoring future repo config.
    let workspace = TestWorkspace::new();

    write_workspace_metadata(
        &workspace.path(),
        &WorkspaceMetadata {
            task_id: Some("ABC-123".to_owned()),
            project: None,
            parent: None,
        },
    )
    .expect("metadata writes");

    assert_eq!(
        fs::read_to_string(workspace.path().join(".jx/.gitignore")).expect("gitignore"),
        "/.gitignore\n/workspace.toml\n/stack.toml\n"
    );
    assert_eq!(
        read_workspace_metadata(&workspace.path()).expect("metadata reads"),
        WorkspaceMetadata {
            task_id: Some("ABC-123".to_owned()),
            project: None,
            parent: None,
        }
    );
}

#[test]
fn github_user_name_cache_uses_global_cache_map_shape() {
    // Verifies: display-name cache is compact TOML keyed by login instead of array entries.
    let workspace = TestWorkspace::new();
    let environment = RuntimeEnvironment::new(
        workspace.path(),
        [(
            "XDG_CACHE_HOME".to_owned(),
            workspace.path().join("cache").display().to_string(),
        )],
    );
    let now = chrono::DateTime::parse_from_rfc3339("2026-06-05T12:00:00Z")
        .expect("timestamp parses")
        .with_timezone(&chrono::Utc);
    let mut cache = GitHubUserNameCache::default();
    cache.upsert("human-reviewer", Some("Human Reviewer"), now);

    write_github_user_name_cache(&environment, &cache).expect("cache writes");

    let contents = fs::read_to_string(
        workspace
            .path()
            .join("cache")
            .join("jx")
            .join("github-users.toml"),
    )
    .expect("cache file reads");
    assert!(contents.contains("[users."));
    assert!(!contents.contains("[[users]]"));
    assert!(contents.contains("human-reviewer"));
    assert!(contents.contains("name = \"Human Reviewer\""));
    assert_eq!(
        read_github_user_name_cache(&environment)
            .expect("cache reads")
            .fresh_name("human-reviewer", now),
        Some(Some("Human Reviewer".to_owned()))
    );
}

#[test]
fn github_auth_cache_round_trips_authenticated_login() {
    // Verifies: publish planning can reuse stable authenticated identity across invocations.
    let workspace = TestWorkspace::new();
    let environment = RuntimeEnvironment::new(
        workspace.path(),
        [(
            "XDG_CACHE_HOME".to_owned(),
            workspace.path().join("cache").display().to_string(),
        )],
    );
    let now = chrono::DateTime::parse_from_rfc3339("2026-06-05T12:00:00Z")
        .expect("timestamp parses")
        .with_timezone(&chrono::Utc);
    let token_source = TokenSource::Environment("JX_GITHUB_TOKEN");
    let mut cache = GitHubAuthCache::default();
    cache.upsert_login(&token_source, "example-user", now);

    write_github_auth_cache(&environment, &cache).expect("cache writes");

    assert_eq!(
        read_github_auth_cache(&environment)
            .expect("cache reads")
            .fresh_login(&token_source, now),
        Some("example-user".to_owned())
    );
}

#[test]
fn github_auth_cache_expires_after_30_days() {
    // Verifies: authenticated identity is reused for normal publish loops but eventually refreshes.
    let cached_at = chrono::DateTime::parse_from_rfc3339("2026-01-01T12:00:00Z")
        .expect("timestamp parses")
        .with_timezone(&chrono::Utc);
    let fresh_at = cached_at + chrono::Duration::days(GITHUB_AUTH_CACHE_TTL_DAYS);
    let expired_at = fresh_at + chrono::Duration::seconds(1);
    let token_source = TokenSource::Environment("JX_GITHUB_TOKEN");
    let mut cache = GitHubAuthCache::default();
    cache.upsert_login(&token_source, "example-user", cached_at);

    assert_eq!(
        cache.fresh_login(&token_source, fresh_at),
        Some("example-user".to_owned())
    );
    assert_eq!(cache.fresh_login(&token_source, expired_at), None);
}

#[test]
fn github_user_name_cache_expires_after_180_days() {
    // Verifies: cached names stay long-lived but eventually refresh from GitHub.
    let cached_at = chrono::DateTime::parse_from_rfc3339("2026-01-01T12:00:00Z")
        .expect("timestamp parses")
        .with_timezone(&chrono::Utc);
    let fresh_at = cached_at + chrono::Duration::days(GITHUB_USER_NAME_CACHE_TTL_DAYS);
    let expired_at = fresh_at + chrono::Duration::seconds(1);
    let mut cache = GitHubUserNameCache::default();
    cache.upsert("human-reviewer", Some("Human Reviewer"), cached_at);

    assert_eq!(
        cache.fresh_name("human-reviewer", fresh_at),
        Some(Some("Human Reviewer".to_owned()))
    );
    assert_eq!(cache.fresh_name("human-reviewer", expired_at), None);
    assert_eq!(
        cache.cached_name("human-reviewer"),
        Some(Some("Human Reviewer".to_owned()))
    );
}

#[test]
fn stack_metadata_missing_file_returns_default() {
    // Verifies: Stack state is optional until a repository explicitly tracks a stack.
    let workspace = TestWorkspace::new();

    let metadata = read_stack_metadata(&workspace.path()).expect("metadata reads");

    assert_eq!(metadata, StackMetadata::default());
}

#[test]
fn stack_metadata_write_creates_ignored_state_file() {
    // Verifies: Stack metadata and its colocated ignore file both stay local to the checkout.
    let workspace = TestWorkspace::new();

    write_stack_metadata(
        &workspace.path(),
        &StackMetadata {
            version: 1,
            work_item_handler_runs: Vec::new(),
            nodes: vec![StackMetadataNode {
                branch: "topic/child".to_owned(),
                base_branch: "topic/root".to_owned(),
                parent_branch: Some("topic/root".to_owned()),
                pull_request: Some(12),
                parent_pull_request: Some(11),
                title: "Child".to_owned(),
                url: None,
                draft: true,
                merged: false,
                work_ids: Vec::new(),
                fixes_work_ids: Vec::new(),
            }],
        },
    )
    .expect("metadata writes");

    assert_eq!(
        fs::read_to_string(workspace.path().join(".jx/.gitignore")).expect("gitignore"),
        "/.gitignore\n/workspace.toml\n/stack.toml\n"
    );
    assert_eq!(
        read_stack_metadata(&workspace.path()).expect("metadata reads"),
        StackMetadata {
            version: 1,
            work_item_handler_runs: Vec::new(),
            nodes: vec![StackMetadataNode {
                branch: "topic/child".to_owned(),
                base_branch: "topic/root".to_owned(),
                parent_branch: Some("topic/root".to_owned()),
                pull_request: Some(12),
                parent_pull_request: Some(11),
                title: "Child".to_owned(),
                url: None,
                draft: true,
                merged: false,
                work_ids: Vec::new(),
                fixes_work_ids: Vec::new(),
            }],
        }
    );
}

#[test]
fn stack_metadata_only_binds_verified_legacy_requests_to_the_current_origin() {
    let workspace = TestWorkspace::new();
    let project = RequestRepository {
        host: "gitlab.com".to_owned(),
        slug: "example/project".to_owned(),
    };
    let other = RequestRepository {
        host: "github.com".to_owned(),
        slug: project.slug.clone(),
    };
    let mut legacy = StackMetadata {
        version: 1,
        nodes: vec![StackMetadataNode {
            branch: "topic".to_owned(),
            base_branch: "main".to_owned(),
            parent_branch: None,
            pull_request: Some(12),
            parent_pull_request: None,
            title: "Saved".to_owned(),
            url: None,
            draft: false,
            merged: false,
            work_ids: Vec::new(),
            fixes_work_ids: Vec::new(),
        }],
        ..StackMetadata::default()
    };
    write_stack_metadata(&workspace.path(), &legacy).unwrap();
    assert!(
        read_origin_stack_metadata(&workspace.path(), &project, StackMetadataTrust::Verified)
            .unwrap()
            .nodes
            .is_empty()
    );
    assert!(matches!(
        read_origin_stack_metadata(
            &workspace.path(),
            &project,
            StackMetadataTrust::ExtendVerified
        ),
        Err(RepositoryError::UnverifiedStackMetadata { .. })
    ));
    legacy.nodes[0].url = Some(project.request_url(12));
    write_origin_stack_metadata(&workspace.path(), &project, &legacy).unwrap();
    assert!(
        read_origin_stack_metadata(&workspace.path(), &project, StackMetadataTrust::Verified)
            .unwrap()
            .nodes
            .is_empty()
    );
    write_stack_metadata(&workspace.path(), &legacy).unwrap();
    assert_eq!(
        read_origin_stack_metadata(&workspace.path(), &project, StackMetadataTrust::Verified)
            .unwrap(),
        legacy
    );
    assert!(
        read_origin_stack_metadata(&workspace.path(), &other, StackMetadataTrust::Verified)
            .unwrap()
            .nodes
            .is_empty()
    );

    write_origin_stack_metadata(&workspace.path(), &project, &legacy).unwrap();
    assert_eq!(read_stack_metadata(&workspace.path()).unwrap(), legacy);
    assert_eq!(
        read_origin_stack_metadata(&workspace.path(), &project, StackMetadataTrust::Verified)
            .unwrap(),
        legacy
    );
    assert!(matches!(
        read_origin_stack_metadata(&workspace.path(), &other, StackMetadataTrust::Verified),
        Err(RepositoryError::StackMetadataOriginChanged { .. })
    ));
    assert!(matches!(
        write_origin_stack_metadata(&workspace.path(), &other, &legacy),
        Err(RepositoryError::StackMetadataOriginChanged { .. })
    ));
    assert_eq!(read_stack_metadata(&workspace.path()).unwrap(), legacy);
}

#[test]
fn stack_metadata_write_preserves_handler_ledger_without_nodes() {
    // Verifies: completed-stack pruning does not erase the side-effect ledger needed to avoid duplicate handlers.
    let workspace = TestWorkspace::new();
    let metadata = StackMetadata {
        version: 1,
        work_item_handler_runs: vec![StackMetadataWorkItemHandlerRun {
            handler: "resolve-work".to_owned(),
            work_id: "ABC-123".to_owned(),
            pull_request: 101,
        }],
        nodes: Vec::new(),
    };

    write_stack_metadata(&workspace.path(), &metadata).expect("metadata writes");

    assert_eq!(
        read_stack_metadata(&workspace.path()).expect("metadata reads"),
        metadata
    );
}

#[test]
fn discovers_workspace_from_nested_directory() {
    // Verifies: Discovers workspace from nested directory.
    let workspace = TestWorkspace::new();
    workspace.write_git_config(
        r#"
[remote "origin"]
    url = git@github.com:example-owner/example-repo.git
"#,
    );
    let nested = workspace.create_dir("src/nested");
    let environment = RuntimeEnvironment::new(nested, []);

    let context = RepositoryContext::discover(&environment).expect("context discovers");

    assert_eq!(context.workspace_root, workspace.path());
    assert_eq!(context.token_source, TokenSource::Missing);
    assert_eq!(context.config.summary(), "defaults");
    assert!(context.config.repo.base.reviewers.is_empty());
}

#[test]
fn loads_default_reviewers_from_project_config() {
    // Verifies: Loads default reviewers from project config.
    let workspace = TestWorkspace::new();
    workspace.write_git_config(origin_config());
    workspace.write_file(
        ".jx/config.toml",
        r#"
[repo]
reviewers = ["example-reviewer", "second-reviewer"]
"#,
    );
    let environment = RuntimeEnvironment::new(workspace.path(), []);

    let context = RepositoryContext::discover(&environment).expect("context discovers");

    assert_eq!(context.config.summary(), "present");
    assert_eq!(
        context.config.reviewer_summary(&context.origin.github),
        "2 configured reviewers"
    );
    assert_eq!(
        context.config.repo.base.reviewers,
        reviewer_users(["example-reviewer", "second-reviewer"])
    );
}

#[test]
fn loads_diff_tools_from_project_config() {
    // Verifies: Diff config records default external and pipe tools for jx diff rendering.
    let workspace = TestWorkspace::new();
    workspace.write_git_config(origin_config());
    workspace.write_file(
        ".jx/config.toml",
        r#"
[diff]
default_tool = "difft"

[diff.tools.difft]
mode = "external"
command = "difft"
args = ["--color=always", "--display=side-by-side"]

[diff.tools.delta]
mode = "pipe"
producer_args = ["-w", "--git"]
command = "delta"
args = ["--features", "jj-diff"]
"#,
    );
    let environment = RuntimeEnvironment::new(workspace.path(), []);

    let context = RepositoryContext::discover(&environment).expect("context discovers");

    assert_eq!(context.config.diff.default_tool.as_deref(), Some("difft"));
    assert_eq!(context.config.diff.tools.len(), 2);
    assert_eq!(
        context.config.diff.tools.get("difft"),
        Some(&DiffToolConfig::External(ExternalDiffToolConfig {
            command: "difft".to_owned(),
            args: vec![
                "--color=always".to_owned(),
                "--display=side-by-side".to_owned()
            ],
        }))
    );
    assert_eq!(
        context.config.diff.tools.get("delta"),
        Some(&DiffToolConfig::Pipe(PipeDiffToolConfig {
            producer_args: vec!["-w".to_owned(), "--git".to_owned()],
            command: "delta".to_owned(),
            args: vec!["--features".to_owned(), "jj-diff".to_owned()],
        }))
    );
}

#[test]
fn project_diff_config_overrides_global_default_and_tool() {
    // Verifies: Diff scalars and same-name tools follow the normal later-file override rules.
    let workspace = TestWorkspace::new();
    workspace.write_git_config(origin_config());
    workspace.write_file(
        ".config/jx/00-base.toml",
        r#"
[diff]
default_tool = "delta"

[diff.tools.difft]
mode = "external"
command = "difft"
args = ["--display=inline"]

[diff.tools.delta]
mode = "pipe"
producer_args = ["--git"]
command = "delta"
"#,
    );
    workspace.write_file(
        ".jx/config.toml",
        r#"
[diff]
default_tool = "difft"

[diff.tools.difft]
mode = "external"
command = "difft"
args = ["--display=side-by-side"]
"#,
    );
    let environment = RuntimeEnvironment::new(workspace.path(), workspace.home_environment());

    let context = RepositoryContext::discover(&environment).expect("context discovers");

    assert_eq!(context.config.diff.default_tool.as_deref(), Some("difft"));
    assert_eq!(context.config.diff.tools.len(), 2);
    assert_eq!(
        context.config.diff.tools.get("difft"),
        Some(&DiffToolConfig::External(ExternalDiffToolConfig {
            command: "difft".to_owned(),
            args: vec!["--display=side-by-side".to_owned()],
        }))
    );
}

#[test]
fn layout_resolves_project_and_managed_workspace_destinations() {
    // Verifies: The same layout identity places primary checkouts visibly and workspaces under `.work`.
    let environment =
        RuntimeEnvironment::new("/tmp", [("HOME".to_owned(), "/Users/example".to_owned())]);
    let identity = RepositoryIdentity {
        source: "github".to_owned(),
        host: "github.com".to_owned(),
        owner: "example-owner".to_owned(),
        repo: "example-repo".to_owned(),
    };
    let config = LayoutConfig::default();

    assert_eq!(
        config
            .project_destination(&identity, &environment)
            .expect("project path"),
        PathBuf::from("/Users/example/src/github.com/example-owner/example-repo")
    );
    assert_eq!(
        config
            .workspace_destination(&identity, "fix", &environment)
            .expect("workspace path"),
        PathBuf::from("/Users/example/src/.work/github.com/example-owner/example-repo/fix")
    );
    assert_eq!(
        config
            .identity_for_workspace_root(
                Path::new("/Users/example/src/.work/github.com/example-owner/example-repo/fix"),
                &environment,
            )
            .expect("managed workspace identity"),
        identity
    );
}

#[test]
fn layout_rejects_invalid_workspace_names() {
    // Verifies: Workspace names stay single safe path segments inside the hidden layout.
    let environment =
        RuntimeEnvironment::new("/tmp", [("HOME".to_owned(), "/Users/example".to_owned())]);
    let identity = RepositoryIdentity {
        source: "github".to_owned(),
        host: "github.com".to_owned(),
        owner: "example-owner".to_owned(),
        repo: "example-repo".to_owned(),
    };

    let error = LayoutConfig::default()
        .workspace_destination(&identity, "bad/name", &environment)
        .expect_err("workspace names are validated");

    assert!(matches!(
        error,
        RepositoryError::InvalidWorkspaceName { .. }
    ));
}

#[test]
fn loads_global_config_from_home_config_path() {
    // Verifies: Loads global config from home config path.
    let workspace = TestWorkspace::new();
    workspace.write_git_config(origin_config());
    workspace.write_file(
        ".config/jx/config.toml",
        r#"
[repo]
reviewers = ["example-reviewer"]

[auth.keychain]
service = "jx-example"
account = "example-user"
"#,
    );
    let environment = RuntimeEnvironment::new(workspace.path(), workspace.home_environment());

    let context = RepositoryContext::discover(&environment).expect("context discovers");

    assert_eq!(
        context.config.paths,
        vec![workspace.path().join(".config/jx/config.toml")]
    );
    assert_eq!(
        context.config.repo.base.reviewers,
        reviewer_users(["example-reviewer"])
    );
    assert_eq!(
        context.token_source,
        TokenSource::Keychain(KeychainConfig {
            service: "jx-example".to_owned(),
            account: "example-user".to_owned(),
        })
    );
}

#[test]
fn loads_global_config_files_in_lexical_order() {
    // Verifies: Global config composes top-level ~/.config/jx/*.toml files in lexical order.
    let workspace = TestWorkspace::new();
    workspace.write_git_config(origin_config());
    workspace.write_file(
        ".config/jx/00-base.toml",
        r#"
[repo]
reviewers = ["global-reviewer"]
"#,
    );
    workspace.write_file(
        ".config/jx/20-work.toml",
        r#"
[repo]
reviewers = ["work-reviewer"]
"#,
    );
    workspace.write_file(
        ".config/jx/10-auth.toml",
        r#"
[repo]
reviewers = ["team-reviewer", "global-reviewer"]

[auth.keychain]
service = "work-jx"
account = "work-user"
"#,
    );
    workspace.write_file(".config/jx/README.md", "ignored");
    let environment = RuntimeEnvironment::new(workspace.path(), workspace.home_environment());

    let context = RepositoryContext::discover(&environment).expect("context discovers");

    assert_eq!(
        context.config.paths,
        vec![
            workspace.path().join(".config/jx/00-base.toml"),
            workspace.path().join(".config/jx/10-auth.toml"),
            workspace.path().join(".config/jx/20-work.toml"),
        ]
    );
    assert_eq!(
        context.config.repo.base.reviewers,
        reviewer_users(["global-reviewer", "team-reviewer", "work-reviewer"])
    );
    assert_eq!(
        context.token_source,
        TokenSource::Keychain(KeychainConfig {
            service: "work-jx".to_owned(),
            account: "work-user".to_owned(),
        })
    );
}

#[test]
fn path_reviewers_add_candidates_for_matching_repo_and_files() {
    // Verifies: Path reviewer config contributes candidates with pattern reasons for matching files.
    let workspace = TestWorkspace::new();
    workspace.write_git_config(origin_config());
    workspace.write_file(
        ".config/jx/00-base.toml",
        r#"
[repo]
reviewers = ["global-reviewer"]

[[repo.rules]]
repo = "example-owner/*"
advance_trunk = true

[[repo.rules.path_reviewers]]
paths = ["foo/bar/**", "bar/bux/*.py"]
reviewers = ["foo-reviewer", "global-reviewer"]

[[repo.rules.path_reviewers]]
paths = ["docs/**"]
reviewers = ["docs-reviewer"]
"#,
    );
    let environment = RuntimeEnvironment::new(workspace.path(), workspace.home_environment());

    let context = RepositoryContext::discover(&environment).expect("context discovers");
    assert!(context
        .config
        .repo
        .advance_trunk_enabled_for(&context.origin.github));
    let candidates = context.config.repo.reviewer_candidates_for(
        &context.origin.github,
        &[
            "foo/bar/baz.rs".to_owned(),
            "bar/bux/boo.py".to_owned(),
            "docs/readme.md".to_owned(),
        ],
    );

    assert_eq!(
        candidates,
        vec![
            reviewer_user_candidate(
                "foo-reviewer",
                ["foo/bar/** matched 1 file", "bar/bux/*.py matched 1 file"],
            ),
            reviewer_user_candidate(
                "global-reviewer",
                ["foo/bar/** matched 1 file", "bar/bux/*.py matched 1 file"],
            ),
            reviewer_user_candidate("docs-reviewer", ["docs/** matched 1 file"]),
        ]
    );
}

#[test]
fn reviewer_completion_uses_repo_level_matching_rules() {
    // Verifies: Reviewer completion offers base, wildcard, and exact repo reviewers without path-rule noise.
    let workspace = TestWorkspace::new();
    workspace.write_git_config(origin_config());
    workspace.write_file(
        ".config/jx/00-base.toml",
        r#"
[repo]
reviewers = ["base-reviewer", "ExampleOrg/platform"]

[[repo.path_reviewers]]
paths = ["docs/**"]
reviewers = ["docs-owner"]

[[repo.rules]]
repo = "example-owner/*"
reviewers = ["area-reviewer", "base-reviewer"]

[[repo.rules]]
repo = "example-owner/example-repo"
reviewers = ["repo-reviewer", "ExampleOrg/platform"]

[[repo.rules]]
repo = "other-owner/*"
reviewers = ["external-reviewer"]
"#,
    );
    let environment = RuntimeEnvironment::new(workspace.path(), workspace.home_environment());

    let context = RepositoryContext::discover(&environment).expect("context discovers");

    assert_eq!(
        context
            .config
            .repo
            .reviewer_completion_for(&context.origin.github),
        vec![
            ReviewerTarget::user("base-reviewer"),
            ReviewerTarget::team("ExampleOrg/platform", "platform"),
            ReviewerTarget::user("area-reviewer"),
            ReviewerTarget::user("repo-reviewer"),
        ]
    );
}

#[test]
fn sync_rebase_strategy_composes_for_matching_repo() {
    // Verifies: repo-scoped sync strategy stays default-preserving while allowing repo overrides.
    let workspace = TestWorkspace::new();
    workspace.write_git_config(origin_config());
    workspace.write_file(
        ".jx/config.toml",
        r#"
[repo.sync]
push_access = false
rebase_strategy = "always"
rebase_needed_labels = ["global-rebase"]

[[repo.rules]]
repo = "example-owner/*"

[repo.rules.sync]
push_access = true
rebase_strategy = "stack_green_pull_requests"
rebase_needed_labels = ["rebase-needed", "team/backend"]
"#,
    );
    let environment = RuntimeEnvironment::new(workspace.path(), []);

    let context = RepositoryContext::discover(&environment).expect("context discovers");
    let sync = context.config.repo.sync_for(&context.origin.github);

    assert_eq!(
        sync.rebase_strategy(),
        RepoSyncRebaseStrategy::StackGreenPullRequests
    );
    assert_eq!(sync.push_access(), Some(true));
    assert!(sync.assumes_push_access());
    assert_eq!(
        sync.rebase_needed_labels,
        vec![
            "global-rebase".to_owned(),
            "rebase-needed".to_owned(),
            "team/backend".to_owned(),
        ]
    );
    assert!(sync.matches_rebase_needed_label("team/backend"));
    assert!(!sync.matches_rebase_needed_label("team/web"));
}

#[test]
fn stack_status_review_gate_checks_compose_for_matching_repo() {
    // Verifies: Stack status check classification can be scoped by repository policy.
    let workspace = TestWorkspace::new();
    workspace.write_git_config(origin_config());
    workspace.write_file(
        ".jx/config.toml",
        r#"
[repo.stack_status]
ignored_checks = ["^global-noise-check$"]
ignored_labels = ["global-noise"]
ignored_label_patterns = ["^global-category: .*"]
ignored_labels_when_merged = ["global-merge-noise"]
hidden_labels = [
  { label = "global-ready", when = ["NOT_DRAFT", "TARGETS_DEFAULT_BRANCH"] },
]
auto_merge_labels = [
  { label = "global-auto-merge", when = ["TARGETS_DEFAULT_BRANCH"] },
]
ignored_reviewers = ["^global-bot$"]
review_gate_checks = ["^global approval$"]
auto_merge_prerequisite_checks = ["^global manual action$"]
review_wait_threshold = "8h"

[[repo.stack_status.title_rewrites]]
pattern = "^\\[([A-Z]+-[0-9]+)\\] (.+)$"
replace = "$1: $2"

[[repo.stack_status.label_rewrites]]
pattern = "^global-long-label$"
replace = "global-short"

[[repo.rules]]
repo = "example-owner/*"

[repo.rules.stack_status]
ignored_checks = ["^repo-noise-check.*"]
ignored_labels = ["repo-noise-label"]
ignored_label_patterns = ["^repo-category: .*"]
ignored_labels_when_merged = ["repo-merge-noise-label"]
hidden_labels = [
  { label = "repo-ready", when = ["NOT_DRAFT", "TARGETS_DEFAULT_BRANCH"] },
]
auto_merge_labels = [
  { label = "repo-auto-merge", when = ["TARGETS_DEFAULT_BRANCH"] },
]
ignored_reviewers = ["^repo-bot-.*$"]
review_gate_checks = ["^repo approval.*$"]
auto_merge_prerequisite_checks = ["^repo manual action.*$"]
review_wait_threshold = "4h"

[[repo.rules.stack_status.title_rewrites]]
pattern = "^Draft: (.+)$"
replace = "$1"

[[repo.rules.stack_status.title_rewrites]]
pattern = "^(?:feat|fix)\\([^)]+\\):\\s+(.+)$"
replace = "$1"

[[repo.rules.stack_status.title_rewrites]]
pattern = "^(.+?)\\s+(?:\\(|\\[)([A-Z][A-Z0-9]+-[0-9]+)(?:\\)|\\])(\\s+\\[[0-9]+/[0-9]+\\])?$"
replace = "$2: $1$3"

[[repo.rules.stack_status.label_rewrites]]
pattern = "^repo-long-label$"
replace = "repo-short"
"#,
    );
    let environment = RuntimeEnvironment::new(workspace.path(), []);

    let context = RepositoryContext::discover(&environment).expect("context discovers");
    let stack_status = context.config.repo.stack_status_for(&context.origin.github);

    assert_eq!(
        stack_status.review_gate_checks,
        vec![
            ReviewGateCheckConfig {
                name: "^global approval$".to_owned(),
            },
            ReviewGateCheckConfig {
                name: "^repo approval.*$".to_owned(),
            },
        ]
    );
    assert!(stack_status.review_gate_checks[1].matches("repo approval required"));
    assert_eq!(
        stack_status.auto_merge_prerequisite_checks,
        vec![
            AutoMergePrerequisiteCheckConfig {
                name: "^global manual action$".to_owned(),
            },
            AutoMergePrerequisiteCheckConfig {
                name: "^repo manual action.*$".to_owned(),
            },
        ]
    );
    assert!(stack_status.matches_auto_merge_prerequisite_check("repo manual action required"));
    assert!(stack_status.ignores_check("global-noise-check"));
    assert!(stack_status.ignores_check("repo-noise-check-required"));
    assert!(stack_status.ignores_label("global-noise"));
    assert!(stack_status.ignores_label("repo-noise-label"));
    assert!(stack_status.ignores_label("global-category: chore"));
    assert!(stack_status.ignores_label("repo-category: feature"));
    assert!(stack_status.ignores_label_when_merged("global-merge-noise"));
    assert!(stack_status.ignores_label_when_merged("repo-merge-noise-label"));
    assert_eq!(
        stack_status.hidden_labels,
        vec![
            HiddenLabelConfig {
                label: "global-ready".to_owned(),
                when: vec![
                    HiddenLabelCondition::NotDraft,
                    HiddenLabelCondition::TargetsDefaultBranch,
                ],
            },
            HiddenLabelConfig {
                label: "repo-ready".to_owned(),
                when: vec![
                    HiddenLabelCondition::NotDraft,
                    HiddenLabelCondition::TargetsDefaultBranch,
                ],
            },
        ]
    );
    assert_eq!(
        stack_status.auto_merge_labels,
        vec![
            AutoMergeLabelConfig {
                label: "global-auto-merge".to_owned(),
                when: vec![HiddenLabelCondition::TargetsDefaultBranch],
            },
            AutoMergeLabelConfig {
                label: "repo-auto-merge".to_owned(),
                when: vec![HiddenLabelCondition::TargetsDefaultBranch],
            },
        ]
    );
    assert!(stack_status.ignores_reviewer("global-bot"));
    assert!(stack_status.ignores_reviewer("repo-bot-helper"));
    assert!(!stack_status.ignores_reviewer("repo-bot"));
    assert_eq!(
        stack_status.review_wait_threshold_seconds,
        Some(4 * 60 * 60)
    );
    assert_eq!(
        stack_status.rewrite_title("[TASK-123] Update endpoint"),
        "TASK-123: Update endpoint"
    );
    assert_eq!(
        stack_status.rewrite_title("Draft: Update endpoint"),
        "Update endpoint"
    );
    assert_eq!(
        stack_status.rewrite_title("feat(scope): Add synthetic operation (TASK-123) [1/3]"),
        "TASK-123: Add synthetic operation [1/3]"
    );
    assert_eq!(
        stack_status.rewrite_label("global-long-label"),
        "global-short"
    );
    assert_eq!(stack_status.rewrite_label("repo-long-label"), "repo-short");
}

#[test]
fn stack_status_ignored_reviewers_reject_invalid_regexes() {
    // Verifies: reviewer filters fail fast when their regex cannot be compiled.
    let workspace = TestWorkspace::new();
    workspace.write_git_config(origin_config());
    workspace.write_file(
        ".jx/config.toml",
        r#"
[repo.stack_status]
ignored_reviewers = ["["]
"#,
    );
    let environment = RuntimeEnvironment::new(workspace.path(), []);

    let error = RepositoryContext::discover(&environment).expect_err("config is rejected");

    assert!(matches!(error, RepositoryError::InvalidConfig { .. }));
    assert!(error.to_string().contains("reviewer-name regex"));
}

#[test]
fn review_ignored_labels_compose_without_changing_stack_status_policy() {
    // Verifies: Review-only label filters layer separately from stack status presentation.
    let workspace = TestWorkspace::new();
    workspace.write_git_config(origin_config());
    workspace.write_file(
        ".jx/config.toml",
        r#"
[repo.stack_status]
ignored_labels = ["stack-noise"]

[repo.review]
ignored_labels = ["global-review-noise"]
ignored_label_patterns = ["^global-review-category: .*"]
hidden_labels = [
  { label = "global-review-ready", when = ["NOT_DRAFT", "TARGETS_DEFAULT_BRANCH"] },
]
ignored_author_response_comments = ["^/global command$"]

[[repo.rules]]
repo = "example-owner/*"

[repo.rules.review]
ignored_labels = ["repo-review-noise-extra"]
ignored_label_patterns = ["^repo-review-category: .*"]
hidden_labels = [
  { label = "repo-review-ready", when = ["NOT_DRAFT", "TARGETS_DEFAULT_BRANCH"] },
]
ignored_author_response_comments = ["^/repo command$"]
"#,
    );
    let environment = RuntimeEnvironment::new(workspace.path(), []);

    let context = RepositoryContext::discover(&environment).expect("context discovers");
    let stack_status = context.config.repo.stack_status_for(&context.origin.github);
    let review = context.config.repo.review_for(&context.origin.github);

    assert!(stack_status.ignores_label("stack-noise"));
    assert!(!stack_status.ignores_label("global-review-noise"));
    assert!(!stack_status.ignores_label("repo-review-noise-extra"));
    assert!(review.ignores_label("global-review-noise"));
    assert!(review.ignores_label("repo-review-noise-extra"));
    assert!(review.ignores_label("global-review-category: chore"));
    assert!(review.ignores_label("repo-review-category: feature"));
    assert_eq!(
        review.hidden_labels,
        vec![
            HiddenLabelConfig {
                label: "global-review-ready".to_owned(),
                when: vec![
                    HiddenLabelCondition::NotDraft,
                    HiddenLabelCondition::TargetsDefaultBranch,
                ],
            },
            HiddenLabelConfig {
                label: "repo-review-ready".to_owned(),
                when: vec![
                    HiddenLabelCondition::NotDraft,
                    HiddenLabelCondition::TargetsDefaultBranch,
                ],
            },
        ]
    );
    assert!(review.ignores_author_response_comment("/global command"));
    assert!(review.ignores_author_response_comment("body\n/repo command\nfooter"));
    assert!(!review.ignores_author_response_comment("/other command"));
}

#[test]
fn legacy_reviewer_rules_alias_still_loads_path_reviewers() {
    // Verifies: Existing config files keep working while new docs use path_reviewers.
    let workspace = TestWorkspace::new();
    workspace.write_git_config(origin_config());
    workspace.write_file(
        ".jx/config.toml",
        r#"
[[repo.reviewer_rules]]
paths = ["src/**"]
reviewers = ["example-reviewer"]
"#,
    );
    let environment = RuntimeEnvironment::new(workspace.path(), []);

    let context = RepositoryContext::discover(&environment).expect("context discovers");
    let candidates = context
        .config
        .repo
        .reviewer_candidates_for(&context.origin.github, &["src/main.rs".to_owned()]);

    assert_eq!(
        candidates,
        vec![reviewer_user_candidate(
            "example-reviewer",
            ["src/** matched 1 file"]
        )]
    );
}

#[test]
fn repo_event_handlers_compose_and_override_for_matching_repo() {
    // Verifies: Event handlers compose by repo rule and can be disabled by handler id.
    let workspace = TestWorkspace::new();
    workspace.write_git_config(origin_config());
    workspace.write_file(
        ".jx/config.toml",
        r#"
[[repo.event_handlers]]
id = "prepare-title"
on = "pull_request.prepare"
when = "has:task"
run = "prepend_task_id"

[[repo.event_handlers]]
id = "label-drafts"
on = "pull_request.created"
when = "is:draft -label:bar"
run = "add_labels"
labels = ["bar"]

[[repo.event_handlers]]
id = "open-unreviewed"
on = "pull_request.created"
when = "-has:reviewers -is:draft"
run = "open_pull_request"

[[repo.rules]]
repo = "example-owner/*"

[[repo.rules.event_handlers]]
id = "open-unreviewed"
enabled = false

[[repo.rules.event_handlers]]
id = "label-unreviewed"
on = "pull_request.created"
when = "-has:reviewers -label:buz"
run = "add_labels"
labels = ["buz", "buz"]
"#,
    );
    let environment = RuntimeEnvironment::new(workspace.path(), []);

    let context = RepositoryContext::discover(&environment).expect("context discovers");
    let handlers = context
        .config
        .repo
        .event_handlers_for(&context.origin.github);

    assert_eq!(handlers.len(), 3);
    assert_eq!(handlers[0].id.as_deref(), Some("prepare-title"));
    assert_eq!(handlers[0].on, RepoEvent::PullRequestPrepare);
    assert_eq!(handlers[0].when.terms.len(), 1);
    assert!(matches!(
        handlers[0].run,
        RepoEventHandlerRun::PrependTaskId
    ));
    assert_eq!(handlers[1].id.as_deref(), Some("label-drafts"));
    assert_eq!(handlers[1].on, RepoEvent::PullRequestCreated);
    assert_eq!(handlers[1].when.terms.len(), 2);
    assert!(matches!(
        &handlers[1].run,
        RepoEventHandlerRun::AddLabels { labels } if labels == &vec!["bar".to_owned()]
    ));
    assert_eq!(handlers[2].id.as_deref(), Some("label-unreviewed"));
    assert!(matches!(
        &handlers[2].run,
        RepoEventHandlerRun::AddLabels { labels } if labels == &vec!["buz".to_owned()]
    ));
}

#[test]
fn repo_pull_request_handlers_compose_and_override_for_matching_repo() {
    // Verifies: PR status handlers compose by repo rule and can be disabled by handler id.
    let workspace = TestWorkspace::new();
    workspace.write_git_config(origin_config());
    workspace.write_file(
        ".jx/config.toml",
        r#"
[[repo.pull_request_handlers]]
id = "notify-merge"
on = "pull_request.merged"
command = ["notify", "{title}"]

[[repo.pull_request_handlers]]
id = "audit-merge"
on = "pull_request.merged"
command = ["audit", "{pr_number}"]

[[repo.rules]]
repo = "example-owner/*"

[[repo.rules.pull_request_handlers]]
id = "notify-merge"
enabled = false

[[repo.rules.pull_request_handlers]]
id = "local-merge"
on = "pull_request.merged"
command = ["local", "{repo}"]
"#,
    );
    let environment = RuntimeEnvironment::new(workspace.path(), []);

    let context = RepositoryContext::discover(&environment).expect("context discovers");
    let handlers = context
        .config
        .repo
        .pull_request_handlers_for(&context.origin.github);

    assert_eq!(handlers.len(), 2);
    assert_eq!(handlers[0].id.as_deref(), Some("audit-merge"));
    assert_eq!(handlers[0].on, RepoPullRequestEvent::Merged);
    assert_eq!(
        handlers[0].command,
        vec!["audit".to_owned(), "{pr_number}".to_owned()]
    );
    assert_eq!(handlers[1].id.as_deref(), Some("local-merge"));
    assert_eq!(
        handlers[1].command,
        vec!["local".to_owned(), "{repo}".to_owned()]
    );
}

#[test]
fn repo_pull_request_handlers_reject_invalid_shape() {
    // Verifies: PR handler config requires supported events and command argv.
    let cases = [
        (
            "[[repo.pull_request_handlers]]\non = \"pull_request.closed\"\ncommand = [\"notify\"]",
            "unsupported pull request handler event",
        ),
        (
            "[[repo.pull_request_handlers]]\non = \"pull_request.merged\"",
            "command",
        ),
        (
            "[[repo.pull_request_handlers]]\non = \"pull_request.merged\"\ncommand = []",
            "must not be empty",
        ),
        ("[[repo.pull_request_handlers]]\nenabled = false", "id"),
        (
            "[[repo.pull_request_handlers]]\nid = \"disabled\"\nenabled = false",
            "",
        ),
    ];

    for (contents, expected) in cases {
        let workspace = TestWorkspace::new();
        workspace.write_git_config(origin_config());
        workspace.write_file(".jx/config.toml", contents);
        let environment = RuntimeEnvironment::new(workspace.path(), []);
        let result = RepositoryContext::discover(&environment);

        if expected.is_empty() {
            result.expect("disabled PR handler with id is accepted");
        } else {
            let error = result.expect_err("invalid PR handler is rejected");
            assert!(error.to_string().contains(expected), "{contents}: {error}");
        }
    }
}

#[test]
fn repo_hooks_compose_override_disable_and_filter_by_event() {
    // Verifies: Lifecycle hooks compose by repo rule, replace by id, and can be disabled.
    let workspace = TestWorkspace::new();
    workspace.write_git_config(origin_config());
    workspace.write_file(
        ".config/jx/config.toml",
        r#"
[[repo.hooks]]
id = "bazel-shutdown"
on = "workspace.delete.before"
command = ["bazel", "shutdown", "--base"]

[[repo.hooks]]
id = "keep"
on = "workspace.delete.before"
command = ["keep"]

[[repo.rules]]
repo = "example-owner/*"

[[repo.rules.hooks]]
id = "bazel-shutdown"
on = "workspace.delete.before"
command = ["bazel", "shutdown"]

[[repo.rules.hooks]]
id = "keep"
enabled = false

[[repo.rules.hooks]]
id = "bazel-expunge"
on = "workspace.delete.before"
command = ["bazel", "clean", "--expunge"]

[[repo.rules]]
repo = "other-owner/*"

[[repo.rules.hooks]]
id = "ignored"
on = "workspace.delete.before"
command = ["ignored"]
"#,
    );
    let environment = RuntimeEnvironment::new(workspace.path(), workspace.home_environment());

    let context = RepositoryContext::discover(&environment).expect("context discovers");
    let hooks = context
        .config
        .repo
        .hooks_for(&context.origin.github, RepoHookEvent::WorkspaceDeleteBefore);

    assert_eq!(hooks.len(), 2);
    assert_eq!(hooks[0].id, "bazel-shutdown");
    assert_eq!(
        hooks[0].command,
        vec!["bazel".to_owned(), "shutdown".to_owned()]
    );
    assert_eq!(hooks[1].id, "bazel-expunge");
    assert_eq!(
        hooks[1].command,
        vec![
            "bazel".to_owned(),
            "clean".to_owned(),
            "--expunge".to_owned()
        ]
    );
}

#[test]
fn repo_hooks_reject_invalid_shape() {
    // Verifies: Hook config requires explicit ids, supported events, and command argv.
    let cases = [
        (
            "[[repo.hooks]]\non = \"workspace.delete.before\"\ncommand = [\"cleanup\"]",
            "id",
        ),
        (
            "[[repo.hooks]]\nid = \"bad-event\"\non = \"workspace.delete.after\"\ncommand = [\"cleanup\"]",
            "unsupported repo hook event",
        ),
        (
            "[[repo.hooks]]\nid = \"missing-command\"\non = \"workspace.delete.before\"",
            "command",
        ),
        (
            "[[repo.hooks]]\nid = \"empty-command\"\non = \"workspace.delete.before\"\ncommand = []",
            "must not be empty",
        ),
        ("[[repo.hooks]]\nid = \"disabled\"\nenabled = false", ""),
    ];

    for (contents, expected) in cases {
        let workspace = TestWorkspace::new();
        workspace.write_git_config(origin_config());
        workspace.write_file(".jx/config.toml", contents);
        let environment = RuntimeEnvironment::new(workspace.path(), []);
        let result = RepositoryContext::discover(&environment);

        if expected.is_empty() {
            result.expect("disabled hook with id is accepted");
        } else {
            let error = result.expect_err("invalid hook is rejected");
            assert!(error.to_string().contains(expected), "{contents}: {error}");
        }
    }
}

#[test]
fn repo_checks_compose_override_and_match_changed_files() {
    // Verifies: Check commands compose by repo rule, replace by id, and run only for matching paths.
    let workspace = TestWorkspace::new();
    workspace.write_git_config(origin_config());
    workspace.write_file(
        ".config/jx/config.toml",
        r#"
[[repo.checks]]
id = "global-docs"
before = ["pull_request"]
paths = ["docs/**"]
command = ["./check-docs"]

[[repo.rules]]
repo = "example-owner/*"

[[repo.rules.checks]]
id = "api-contract"
before = ["pull_request", "sync", "sync"]
paths = ["api/**"]
command = ["./scripts/check-api-contract"]
"#,
    );
    workspace.write_file(
        ".jx/config.toml",
        r#"
[[repo.rules]]
repo = "example-owner/example-repo"

[[repo.rules.checks]]
id = "source-check"
before = ["push"]
paths = ["src/**"]
command = ["./scripts/check-source"]
"#,
    );
    let environment = RuntimeEnvironment::new(workspace.path(), workspace.home_environment());

    let context = RepositoryContext::discover(&environment).expect("context discovers");
    let pull_request_checks = context.config.repo.checks_for(
        &context.origin.github,
        RepoCheckTrigger::PullRequest,
        &["docs/readme.md".to_owned(), "src/main.rs".to_owned()],
    );
    let push_checks = context.config.repo.checks_for(
        &context.origin.github,
        RepoCheckTrigger::Push,
        &["src/main.rs".to_owned()],
    );

    assert_eq!(pull_request_checks.len(), 1);
    assert_eq!(pull_request_checks[0].id, "global-docs");
    assert_eq!(push_checks.len(), 1);
    assert_eq!(push_checks[0].id, "source-check");
    assert_eq!(
        push_checks[0].command,
        vec!["./scripts/check-source".to_owned()]
    );
}

#[test]
fn repo_checks_reject_invalid_shape() {
    // Verifies: Check config requires explicit triggers, path globs, and command argv.
    let cases = [
        ("[[repo.checks]]\nid = \"missing-before\"\npaths = [\"src/**\"]\ncommand = [\"check\"]", "before"),
        ("[[repo.checks]]\nid = \"bad-before\"\nbefore = [\"commit\"]\npaths = [\"src/**\"]\ncommand = [\"check\"]", "unsupported trigger"),
        ("[[repo.checks]]\nid = \"missing-paths\"\nbefore = [\"push\"]\ncommand = [\"check\"]", "paths"),
        ("[[repo.checks]]\nid = \"bad-glob\"\nbefore = [\"push\"]\npaths = [\"[\"]\ncommand = [\"check\"]", "glob"),
        ("[[repo.checks]]\nid = \"missing-command\"\nbefore = [\"push\"]\npaths = [\"src/**\"]", "command"),
    ];

    for (contents, expected) in cases {
        let workspace = TestWorkspace::new();
        workspace.write_git_config(origin_config());
        workspace.write_file(".jx/config.toml", contents);
        let environment = RuntimeEnvironment::new(workspace.path(), []);

        let error =
            RepositoryContext::discover(&environment).expect_err("invalid check is rejected");

        assert!(error.to_string().contains(expected), "{contents}: {error}");
    }
}

#[test]
fn repo_event_handlers_reject_invalid_shape() {
    // Verifies: Handler config validates event names, actions, and query terms up front.
    let cases = [
        (
            "[[repo.event_handlers]]\non = \"pull_request.closed\"\nrun = \"open_pull_request\"",
            "pull_request.created",
        ),
        (
            "[[repo.event_handlers]]\non = \"pull_request.created\"\nwhen = \"no:reviewers\"\nrun = \"open_pull_request\"",
            "unsupported term",
        ),
        (
            "[[repo.event_handlers]]\non = \"pull_request.created\"\nrun = \"add_labels\"",
            "labels",
        ),
        (
            "[[repo.event_handlers]]\nid = \"missing-event\"\nenabled = false",
            "",
        ),
        (
            "[[repo.event_handlers]]\nenabled = false",
            "id",
        ),
    ];

    for (contents, expected) in cases {
        let workspace = TestWorkspace::new();
        workspace.write_git_config(origin_config());
        workspace.write_file(".jx/config.toml", contents);
        let environment = RuntimeEnvironment::new(workspace.path(), []);
        let result = RepositoryContext::discover(&environment);

        if expected.is_empty() {
            result.expect("disabled handler with id is accepted");
        } else {
            let error = result.expect_err("invalid event handler is rejected");
            assert!(error.to_string().contains(expected), "{contents}: {error}");
        }
    }
}

#[test]
fn reviewer_config_accepts_github_team_reviewers() {
    // Verifies: Reviewer entries can target GitHub teams with `org/team` syntax.
    let workspace = TestWorkspace::new();
    workspace.write_git_config(origin_config());
    workspace.write_file(
        ".jx/config.toml",
        r#"
[repo]
reviewers = ["ExampleOrg/platform"]

[[repo.path_reviewers]]
paths = ["src/**"]
reviewers = ["Foo/bar"]
"#,
    );
    let environment = RuntimeEnvironment::new(workspace.path(), []);

    let context = RepositoryContext::discover(&environment).expect("context discovers");
    let candidates = context
        .config
        .repo
        .reviewer_candidates_for(&context.origin.github, &["src/main.rs".to_owned()]);

    assert_eq!(
        candidates,
        vec![reviewer_team_candidate(
            "Foo/bar",
            "bar",
            ["src/** matched 1 file"]
        )]
    );
}

#[test]
fn path_reviewers_ignore_other_repos_and_unmatched_files() {
    // Verifies: Path reviewer config is gated by repo slug and selected commit paths.
    let config = RepoConfig {
        base: RepoPolicyConfig {
            reviewers: reviewer_users(["global-reviewer"]),
            ..RepoPolicyConfig::default()
        },
        rules: vec![RepoRuleConfig {
            repo: "example-owner/example-repo".to_owned(),
            policy: RepoPolicyConfig {
                reviewer_rules: vec![ReviewerPathRule {
                    paths: vec!["foo/bar/**".to_owned()],
                    reviewers: reviewer_users(["foo-reviewer"]),
                }],
                ..RepoPolicyConfig::default()
            },
        }],
    };
    let other_repository = GitHubRepository {
        owner: "other-owner".to_owned(),
        name: "example-repo".to_owned(),
    };
    let matching_repository = GitHubRepository {
        owner: "example-owner".to_owned(),
        name: "example-repo".to_owned(),
    };

    assert_eq!(
        config.reviewer_candidates_for(&other_repository, &["foo/bar/baz.rs".to_owned()]),
        Vec::<ReviewerCandidate>::new()
    );
    assert_eq!(
        config.reviewer_candidates_for(&matching_repository, &["src/main.rs".to_owned()]),
        Vec::<ReviewerCandidate>::new()
    );
}

#[test]
fn workspace_shared_paths_compose_normalize_and_deduplicate_for_matching_repo() {
    // Verifies: Effective shared workspace paths preserve policy order after normalization and dedupe.
    let workspace = TestWorkspace::new();
    workspace.write_git_config(origin_config());
    workspace.write_file(
        ".config/jx/00-base.toml",
        r#"
[repo]
workspace_shared_paths = [" .pi ", "./tools//state", ".pi"]

[[repo.rules]]
repo = "example-owner/*"
workspace_shared_paths = [" .agent/state "]

[[repo.rules]]
repo = "other-owner/*"
workspace_shared_paths = ["ignored"]
"#,
    );
    workspace.write_file(
        ".jx/config.toml",
        r#"
[repo]
workspace_shared_paths = ["./.cache/jx", "tools/state"]

[[repo.rules]]
repo = "example-owner/example-repo"
workspace_shared_paths = [".local", ".cache/jx"]
"#,
    );
    let environment = RuntimeEnvironment::new(workspace.path(), workspace.home_environment());

    let context = RepositoryContext::discover(&environment).expect("context discovers");

    assert_eq!(
        context
            .config
            .repo
            .workspace_shared_paths_for(&context.origin.github)
            .expect("shared paths resolve"),
        vec![".pi", "tools/state", ".cache/jx", ".agent/state", ".local"]
    );
}

#[test]
fn workspace_shared_paths_reject_invalid_path_shapes() {
    // Verifies: Shared workspace path config accepts only normalized repo-relative paths.
    let cases = [
        ("[repo]\nworkspace_shared_paths = [\"\"]", "empty paths"),
        (
            "[repo]\nworkspace_shared_paths = [\"/absolute\"]",
            "repo-relative",
        ),
        (
            "[repo]\nworkspace_shared_paths = [\"../outside\"]",
            "must not contain `..`",
        ),
        (
            "[repo]\nworkspace_shared_paths = [\"foo/../bar\"]",
            "must not contain `..`",
        ),
        ("[repo]\nworkspace_shared_paths = [\".\"]", "empty paths"),
        (
            "[repo]\nworkspace_shared_paths = [\"foo\\\\bar\"]",
            "forward slash",
        ),
        (
            "[repo]\nworkspace_shared_paths = [\"C:/absolute\"]",
            "repo-relative",
        ),
    ];

    for (contents, expected_message) in cases {
        let workspace = TestWorkspace::new();
        workspace.write_git_config(origin_config());
        workspace.write_file(".jx/config.toml", contents);
        let environment = RuntimeEnvironment::new(workspace.path(), []);

        let error = RepositoryContext::discover(&environment).expect_err("config is rejected");

        assert!(matches!(error, RepositoryError::InvalidConfig { .. }));
        assert!(
            error.to_string().contains(expected_message),
            "{expected_message}: {error}"
        );
    }
}

#[test]
fn workspace_shared_paths_reject_parent_child_overlaps() {
    // Verifies: Shared workspace paths reject ambiguous parent/child ownership after dedupe.
    let cases = [
        "[repo]\nworkspace_shared_paths = [\"foo\", \"foo/bar\"]",
        r#"
[[repo.rules]]
repo = "example-owner/*"
workspace_shared_paths = ["foo", "foo/bar"]
"#,
    ];

    for contents in cases {
        let workspace = TestWorkspace::new();
        workspace.write_git_config(origin_config());
        workspace.write_file(".jx/config.toml", contents);
        let environment = RuntimeEnvironment::new(workspace.path(), []);

        let error = RepositoryContext::discover(&environment).expect_err("config is rejected");

        assert!(matches!(error, RepositoryError::InvalidConfig { .. }));
        assert!(
            error.to_string().contains("overlapping paths"),
            "overlap should be rejected: {error}"
        );
    }
}

#[test]
fn workspace_shared_paths_reject_effective_parent_child_overlaps() {
    // Verifies: Matching repo policy rejects overlaps across base and matching rule layers.
    let workspace = TestWorkspace::new();
    workspace.write_git_config(origin_config());
    workspace.write_file(
        ".jx/config.toml",
        r#"
[repo]
workspace_shared_paths = [".pi"]

[[repo.rules]]
repo = "example-owner/*"
workspace_shared_paths = [".pi/cache"]
"#,
    );
    let environment = RuntimeEnvironment::new(workspace.path(), []);

    let context = RepositoryContext::discover(&environment).expect("context discovers");
    let error = context
        .config
        .repo
        .workspace_shared_paths_for(&context.origin.github)
        .expect_err("effective policy is rejected");

    assert!(matches!(error, RepositoryError::InvalidConfig { .. }));
    assert!(error.to_string().contains("overlapping paths"));
}

#[test]
fn loads_global_config_file_symlinks() {
    // Verifies: Global config composition accepts symlinked top-level TOML files.
    let workspace = TestWorkspace::new();
    workspace.write_git_config(origin_config());
    workspace.write_file(
        ".config/jx/00-base.toml",
        r#"
[repo]
reviewers = ["global-reviewer"]
"#,
    );
    let target = workspace.path().join("work-config.toml");
    fs::write(
        &target,
        r#"
[repo]
reviewers = ["work-reviewer"]
"#,
    )
    .expect("write symlink target");
    let config_dir = workspace.path().join(".config/jx");
    if let Err(error) = symlink_file(&target, &config_dir.join("10-work.toml")) {
        eprintln!("skipping symlink test because symlinks are unavailable: {error}");
        return;
    }
    let environment = RuntimeEnvironment::new(workspace.path(), workspace.home_environment());

    let context = RepositoryContext::discover(&environment).expect("context discovers");

    assert_eq!(
        context.config.paths,
        vec![
            workspace.path().join(".config/jx/00-base.toml"),
            workspace.path().join(".config/jx/10-work.toml"),
        ]
    );
    assert_eq!(
        context.config.repo.base.reviewers,
        reviewer_users(["global-reviewer", "work-reviewer"])
    );
}

#[test]
fn project_config_does_not_load_fragment_directory() {
    // Verifies: Per-workspace composition is intentionally limited to `.jx/config.toml`.
    let workspace = TestWorkspace::new();
    workspace.write_git_config(origin_config());
    workspace.write_file(
        ".jx/config.toml",
        r#"
[repo]
reviewers = ["project-reviewer"]
"#,
    );
    workspace.write_file(
        ".jx/10-work.toml",
        r#"
[repo]
reviewers = ["work-reviewer"]
"#,
    );
    let environment = RuntimeEnvironment::new(workspace.path(), []);

    let context = RepositoryContext::discover(&environment).expect("context discovers");

    assert_eq!(
        context.config.paths,
        vec![workspace.path().join(".jx/config.toml")]
    );
    assert_eq!(
        context.config.repo.base.reviewers,
        reviewer_users(["project-reviewer"])
    );
}

#[test]
fn project_config_merges_reviewers_and_overrides_global_keychain() {
    // Verifies: Project config composes reviewers while scalar auth settings override globally.
    let workspace = TestWorkspace::new();
    workspace.write_git_config(origin_config());
    workspace.write_file(
        ".config/jx/config.toml",
        r#"
[repo]
reviewers = ["global-reviewer"]

[auth.keychain]
service = "global-jx"
account = "global-user"
"#,
    );
    workspace.write_file(
        ".jx/config.toml",
        r#"
[repo]
reviewers = ["example-reviewer"]
"#,
    );
    let environment = RuntimeEnvironment::new(workspace.path(), workspace.home_environment());

    let context = RepositoryContext::discover(&environment).expect("context discovers");

    assert_eq!(
        context.config.paths,
        vec![
            workspace.path().join(".config/jx/config.toml"),
            workspace.path().join(".jx/config.toml"),
        ]
    );
    assert_eq!(
        context.config.repo.base.reviewers,
        reviewer_users(["global-reviewer", "example-reviewer"])
    );
    assert_eq!(
        context.token_source,
        TokenSource::Keychain(KeychainConfig {
            service: "global-jx".to_owned(),
            account: "global-user".to_owned(),
        })
    );
}

#[test]
fn project_keychain_config_overrides_global_keychain_config() {
    // Verifies: Project keychain config overrides global keychain config.
    let workspace = TestWorkspace::new();
    workspace.write_git_config(origin_config());
    workspace.write_file(
        ".config/jx/config.toml",
        r#"
[auth.keychain]
service = "global-jx"
account = "global-user"
"#,
    );
    workspace.write_file(
        ".jx/config.toml",
        r#"
[auth.keychain]
service = "project-jx"
account = "project-user"
"#,
    );
    let environment = RuntimeEnvironment::new(workspace.path(), workspace.home_environment());

    let context = RepositoryContext::discover(&environment).expect("context discovers");

    assert_eq!(
        context.token_source,
        TokenSource::Keychain(KeychainConfig {
            service: "project-jx".to_owned(),
            account: "project-user".to_owned(),
        })
    );
}

#[test]
fn loads_keychain_token_source_from_project_config() {
    // Verifies: Loads keychain token source from project config.
    let workspace = TestWorkspace::new();
    workspace.write_git_config(origin_config());
    workspace.write_file(
        ".jx/config.toml",
        r#"
[auth.keychain]
service = "jx-example"
account = "example-user"
"#,
    );
    let environment = RuntimeEnvironment::new(workspace.path(), []);

    let context = RepositoryContext::discover(&environment).expect("context discovers");

    assert_eq!(
        context.token_source,
        TokenSource::Keychain(KeychainConfig {
            service: "jx-example".to_owned(),
            account: "example-user".to_owned(),
        })
    );
    assert_eq!(
        context.token_source.summary(),
        "keychain account `example-user` for service `jx-example`"
    );
}

#[test]
fn environment_token_overrides_configured_keychain() {
    // Verifies: Environment token overrides configured keychain.
    let workspace = TestWorkspace::new();
    workspace.write_git_config(origin_config());
    workspace.write_file(
        ".jx/config.toml",
        r#"
[auth.keychain]
service = "jx-example"
account = "example-user"
"#,
    );
    let environment = RuntimeEnvironment::new(
        workspace.path(),
        [("GH_TOKEN".to_owned(), "placeholder-token".to_owned())],
    );

    let context = RepositoryContext::discover(&environment).expect("context discovers");

    assert_eq!(context.token_source, TokenSource::Environment("GH_TOKEN"));
}

#[test]
fn gitlab_token_is_used_only_for_gitlab() {
    let environment = RuntimeEnvironment::new(
        "/workspace",
        [(
            "JX_GITLAB_TOKEN".to_owned(),
            "gitlab-placeholder".to_owned(),
        )],
    );

    let token_source = TokenSource::discover_gitlab(&environment);
    assert_eq!(token_source, TokenSource::Environment("JX_GITLAB_TOKEN"));
    assert_eq!(
        token_source.token(&environment).unwrap().as_deref(),
        Some("gitlab-placeholder")
    );
    assert_eq!(
        TokenSource::discover(&environment, &WorkflowConfig::default()),
        TokenSource::Missing
    );
}

#[test]
fn gitlab_token_does_not_fall_back_to_github_credentials() {
    for gitlab_token in [None, Some(""), Some("  ")] {
        let variables = [(
            "JX_GITHUB_TOKEN".to_owned(),
            "github-placeholder".to_owned(),
        )]
        .into_iter()
        .chain(gitlab_token.map(|token| ("JX_GITLAB_TOKEN".to_owned(), token.to_owned())));
        let environment = RuntimeEnvironment::new("/workspace", variables);

        assert_eq!(
            TokenSource::discover_gitlab(&environment),
            TokenSource::Missing
        );
        assert_eq!(
            TokenSource::discover(&environment, &WorkflowConfig::default()),
            TokenSource::Environment("JX_GITHUB_TOKEN")
        );
    }
}

#[test]
fn trims_and_deduplicates_default_reviewers() {
    // Verifies: Trims and deduplicates default reviewers.
    let workspace = TestWorkspace::new();
    workspace.write_git_config(origin_config());
    workspace.write_file(
        ".jx/config.toml",
        r#"
[repo]
reviewers = [" example-reviewer ", "second-reviewer", "example-reviewer"]
"#,
    );
    let environment = RuntimeEnvironment::new(workspace.path(), []);

    let context = RepositoryContext::discover(&environment).expect("context discovers");

    assert_eq!(
        context.config.repo.base.reviewers,
        reviewer_users(["example-reviewer", "second-reviewer"])
    );
}

#[test]
fn shell_title_rewrites_compose_across_config_layers() {
    // Verifies: global title rewrite rules append in file order and leave the navigation label unchanged.
    let workspace = TestWorkspace::new();
    workspace.write_file(
        ".config/jx/00-base.toml",
        r#"
[shell]
slug_repositories = ["ExampleOrg/*"]

[[shell.title_rewrites]]
pattern = "^ExampleOrg/"
replace = "E/"
"#,
    );
    workspace.write_file(
        ".config/jx/10-team.toml",
        r#"
[[shell.title_rewrites]]
pattern = "^E/backend$"
replace = "E/api"
"#,
    );
    let identity = RepositoryIdentity {
        source: "github".to_owned(),
        host: "github.com".to_owned(),
        owner: "ExampleOrg".to_owned(),
        repo: "backend".to_owned(),
    };
    let environment = RuntimeEnvironment::new(workspace.path(), workspace.home_environment());

    let config = WorkflowConfig::discover_global(&environment).expect("config discovers");

    assert_eq!(
        config.shell.repository_label(&identity),
        "ExampleOrg/backend"
    );
    assert_eq!(config.shell.title_repository_label(&identity), "E/api");
}

#[test]
fn rejects_configured_remotes_legacy_hooks_and_bookmark_roots() {
    // Verifies: Config parsing rejects configured remotes, legacy hook tables, and bookmark roots.
    let cases = [
            ("default_remote = \"origin\"", "default_remote"),
            ("reviewers = []", "reviewers"),
            ("[hooks]\npre_pr = []", "hooks"),
            ("bookmark_root = \"example-user\"", "bookmark_root"),
            ("[remotes]\ndefault = \"origin\"", "remotes"),
            ("[auth]\ntoken = \"placeholder-token\"", "auth.token"),
            (
                "[auth.keychain]\nservice = \"jx-example\"\naccount = \"example-user\"\nlabel = \"GitHub\"",
                "auth.keychain.label",
            ),
            ("[diff]\nrenderer = \"difft\"", "diff.renderer"),
            (
                "[diff.tools.difft]\nmode = \"external\"\ncommand = \"difft\"\nproducer_args = []",
                "diff.tools.difft.producer_args",
            ),
        ];

    for (contents, key) in cases {
        let workspace = TestWorkspace::new();
        workspace.write_git_config(origin_config());
        workspace.write_file(".jx/config.toml", contents);
        let environment = RuntimeEnvironment::new(workspace.path(), []);

        let error = RepositoryContext::discover(&environment).expect_err("config is rejected");

        assert!(
            matches!(error, RepositoryError::UnsupportedConfigKey { key: ref rejected, .. } if rejected == key),
            "{key}: {error}"
        );
    }
}

#[test]
fn rejects_invalid_diff_config() {
    // Verifies: Diff tools require valid mode, command, and default references.
    let cases = [
        ("[diff]\ndefault_tool = \"missing\"", "diff.default_tool"),
        (
            "[diff.tools.difft]\nmode = \"unknown\"\ncommand = \"difft\"",
            "diff.tools.difft.mode",
        ),
        (
            "[diff.tools.difft]\nmode = \"external\"",
            "diff.tools.difft.command",
        ),
        (
            "[diff.tools.delta]\nmode = \"pipe\"\ncommand = \"delta\"\nargs = [\"\"]",
            "diff.tools.delta.args",
        ),
    ];

    for (contents, expected_message) in cases {
        let workspace = TestWorkspace::new();
        workspace.write_git_config(origin_config());
        workspace.write_file(".jx/config.toml", contents);
        let environment = RuntimeEnvironment::new(workspace.path(), []);

        let error = RepositoryContext::discover(&environment).expect_err("config is rejected");

        assert!(
            matches!(error, RepositoryError::InvalidConfig { ref message, .. } if message.contains(expected_message)),
            "{expected_message}: {error}"
        );
    }
}

#[test]
fn rejects_unknown_reviewer_rule_keys() {
    // Verifies: Config parsing rejects unknown reviewer rule keys.
    let workspace = TestWorkspace::new();
    workspace.write_git_config(origin_config());
    workspace.write_file(
        ".jx/config.toml",
        r#"
[[repo.path_reviewers]]
paths = ["src/**"]
reviewers = ["example-reviewer"]
teams = ["example-team"]
"#,
    );
    let environment = RuntimeEnvironment::new(workspace.path(), []);

    let error = RepositoryContext::discover(&environment).expect_err("config is rejected");

    assert!(matches!(
        error,
        RepositoryError::UnsupportedConfigKey { key, .. } if key == "repo.path_reviewers[0].teams"
    ));
}

#[test]
fn rejects_invalid_reviewer_rule_config() {
    // Verifies: Reviewer rules require valid repo, path, and reviewer lists.
    let cases = [
        (
            "[[repo.rules]]\nrepo = \"example-owner\"\nreviewers = [\"example-reviewer\"]",
            "repo.rules[0].repo",
        ),
        (
            "[[repo.path_reviewers]]\npaths = []\nreviewers = [\"example-reviewer\"]",
            "repo.path_reviewers[0].paths",
        ),
        (
            "[[repo.path_reviewers]]\npaths = [\"src/**\"]",
            "repo.path_reviewers[0].reviewers",
        ),
        (
            "[[repo.path_reviewers]]\npaths = [\"src/**\"]\nreviewers = []",
            "repo.path_reviewers[0].reviewers",
        ),
    ];

    for (contents, expected_message) in cases {
        let workspace = TestWorkspace::new();
        workspace.write_git_config(origin_config());
        workspace.write_file(".jx/config.toml", contents);
        let environment = RuntimeEnvironment::new(workspace.path(), workspace.home_environment());

        let error = RepositoryContext::discover(&environment).expect_err("config is rejected");

        assert!(
            error.to_string().contains(expected_message),
            "{expected_message}: {error}"
        );
    }
}

#[test]
fn rejects_invalid_keychain_config() {
    // Verifies: Config parsing rejects invalid keychain settings.
    let cases = [
        ("[auth]\nkeychain = true", "auth.keychain"),
        (
            "[auth.keychain]\naccount = \"example-user\"",
            "auth.keychain.service",
        ),
        (
            "[auth.keychain]\nservice = \"jx-example\"",
            "auth.keychain.account",
        ),
        (
            "[auth.keychain]\nservice = \"\"\naccount = \"example-user\"",
            "auth.keychain.service",
        ),
        (
            "[auth.keychain]\nservice = \"jx-example\"\naccount = 1",
            "auth.keychain.account",
        ),
    ];

    for (contents, expected_message) in cases {
        let workspace = TestWorkspace::new();
        workspace.write_git_config(origin_config());
        workspace.write_file(".jx/config.toml", contents);
        let environment = RuntimeEnvironment::new(workspace.path(), []);

        let error = RepositoryContext::discover(&environment).expect_err("config is rejected");

        assert!(matches!(error, RepositoryError::InvalidConfig { .. }));
        assert!(
            error.to_string().contains(expected_message),
            "{expected_message}: {error}"
        );
    }
}

#[test]
fn rejects_invalid_default_reviewer_shape() {
    // Verifies: Config parsing rejects invalid default reviewer shapes.
    let workspace = TestWorkspace::new();
    workspace.write_git_config(origin_config());
    workspace.write_file(
        ".jx/config.toml",
        r#"
[repo]
reviewers = "example-reviewer"
"#,
    );
    let environment = RuntimeEnvironment::new(workspace.path(), []);

    let error = RepositoryContext::discover(&environment).expect_err("config is rejected");

    assert!(matches!(error, RepositoryError::InvalidConfig { .. }));
    assert!(error.to_string().contains("reviewers"));
}

#[test]
fn rejects_invalid_reviewer_names() {
    // Verifies: Reviewer names are either GitHub logins or one-level `org/team` targets.
    let cases = [
        ("[repo]\nreviewers = [\"/bar\"]", "reviewer name"),
        ("[repo]\nreviewers = [\"Foo/bar/baz\"]", "org/team"),
    ];

    for (contents, expected_message) in cases {
        let workspace = TestWorkspace::new();
        workspace.write_git_config(origin_config());
        workspace.write_file(".jx/config.toml", contents);
        let environment = RuntimeEnvironment::new(workspace.path(), []);

        let error = RepositoryContext::discover(&environment).expect_err("config is rejected");

        assert!(matches!(error, RepositoryError::InvalidConfig { .. }));
        assert!(
            error.to_string().contains(expected_message),
            "{expected_message}: {error}"
        );
    }
}

#[test]
fn rejects_missing_origin() {
    // Verifies: Repository discovery rejects workspaces without an origin remote.
    let workspace = TestWorkspace::new();
    workspace.write_git_config("");
    let environment = RuntimeEnvironment::new(workspace.path(), []);

    let error = RepositoryContext::discover(&environment).expect_err("origin is required");

    assert!(matches!(error, RepositoryError::MissingOrigin));
}

#[test]
fn rejects_non_github_origin() {
    // Verifies: Repository discovery rejects non-GitHub origin URLs.
    let workspace = TestWorkspace::new();
    workspace.write_git_config(
        r#"
[remote "origin"]
    url = https://example.invalid/example-owner/example-repo.git
"#,
    );
    let environment = RuntimeEnvironment::new(workspace.path(), []);

    let error = RepositoryContext::discover(&environment).expect_err("github origin is required");

    assert!(matches!(error, RepositoryError::OriginNotGitHub { .. }));
}

#[test]
fn parses_supported_github_url_shapes() {
    // Verifies: GitHub URL parsing accepts supported HTTPS and SSH remote shapes.
    let cases = [
        "https://github.com/example-owner/example-repo.git",
        "https://github.com/example-owner/example-repo",
        "git@github.com:example-owner/example-repo.git",
        "ssh://git@github.com/example-owner/example-repo.git",
        "ssh://github.com/example-owner/example-repo.git",
    ];

    for case in cases {
        let repository = GitHubRepository::parse(case).expect(case);

        assert_eq!(repository.slug(), "example-owner/example-repo");
    }
}

#[test]
fn rejects_unsupported_github_url_shapes() {
    // Verifies: GitHub URL parsing rejects unsupported remote shapes.
    let cases = [
        "https://example.invalid/example-owner/example-repo.git",
        "https://github.com/example-owner",
        "https://github.com/example-owner/example repo.git",
        "https://github.com/example-owner/example-repo/extra.git",
    ];

    for case in cases {
        assert!(GitHubRepository::parse(case).is_err(), "{case}");
    }
}

fn origin_config() -> &'static str {
    r#"
[remote "origin"]
    url = https://github.com/example-owner/example-repo.git
"#
}

fn symlink_file(target: &Path, link: &Path) -> io::Result<()> {
    #[cfg(unix)]
    {
        std::os::unix::fs::symlink(target, link)
    }
    #[cfg(windows)]
    {
        std::os::windows::fs::symlink_file(target, link)
    }
}

fn test_settings() -> UserSettings {
    UserSettings::from_config_and_home_dir(StackedConfig::with_defaults(), None)
        .expect("test settings")
}

fn reviewer_users(names: impl IntoIterator<Item = &'static str>) -> Vec<ReviewerTarget> {
    names.into_iter().map(ReviewerTarget::user).collect()
}

fn reviewer_user_candidate(
    name: &'static str,
    reasons: impl IntoIterator<Item = &'static str>,
) -> ReviewerCandidate {
    ReviewerCandidate::new(
        ReviewerTarget::user(name),
        reasons.into_iter().map(str::to_owned).collect(),
    )
}

fn reviewer_team_candidate(
    name: &'static str,
    slug: &'static str,
    reasons: impl IntoIterator<Item = &'static str>,
) -> ReviewerCandidate {
    ReviewerCandidate::new(
        ReviewerTarget::team(name, slug),
        reasons.into_iter().map(str::to_owned).collect(),
    )
}

fn test_config_remotes(contents: &str) -> Vec<ConfiguredRemote> {
    let mut current_remote = None;
    let mut remotes: Vec<ConfiguredRemote> = Vec::new();

    for raw_line in contents.lines() {
        let line = raw_line.trim();
        if line.starts_with('[') && line.ends_with(']') {
            current_remote = line
                .strip_prefix(r#"[remote "#)
                .and_then(|section| section.strip_prefix('"'))
                .and_then(|section| section.strip_suffix(r#""]"#))
                .map(str::to_owned);
            continue;
        }
        let Some(remote_name) = current_remote.as_deref() else {
            continue;
        };
        let Some((key, value)) = line.split_once('=') else {
            continue;
        };

        if key.trim() == "url" {
            remotes.push(ConfiguredRemote {
                name: remote_name.to_owned(),
                url: value.trim().trim_matches('"').to_owned(),
            });
        }
    }

    remotes
}

fn pull_request_status_record(number: u64, title: &str) -> PullRequestStatusRecord {
    PullRequestStatusRecord {
        number,
        title: title.to_owned(),
        url: Some(format!(
            "https://github.com/example-owner/api-alpha/pull/{number}"
        )),
        created_at: Some("2026-01-01T00:00:00Z".to_owned()),
        head_branch: format!("topic/pr-{number}"),
        base_branch: "main".to_owned(),
        default_branch: Some("main".to_owned()),
        author: Some("example-author".to_owned()),
        assignees: Vec::new(),
        draft: false,
        merged: false,
        closed: false,
        merged_at: None,
        closed_at: None,
        check_status: PullRequestCheckStatus::Passing,
        checks: Vec::new(),
        merge_status: PullRequestMergeStatus::Mergeable,
        review_status: PullRequestReviewStatus::ReviewRequired,
        review_refresh_key: None,
        auto_merge_status: PullRequestAutoMergeStatus::NotConfigured,
        requested_reviewers: ReviewerSelection::default(),
        suggested_reviewers: Vec::new(),
        approved_reviewers: Vec::new(),
        changes_requested_reviewers: Vec::new(),
        commented_reviewers: Vec::new(),
        addressed_reviewers: Vec::new(),
        reviewer_responses: Vec::new(),
        reviewer_mentions: Vec::new(),
        dismissed_reviewers: Vec::new(),
        review_activity: Vec::new(),
        timeline_events: Vec::new(),
        labels: Vec::new(),
        latest_commit_oid: Some(format!("commit-{number}")),
    }
}

fn history_count(store: &PullRequestStore, kind: &str) -> i64 {
    store
        .connection()
        .query_row(
            "SELECT COUNT(*) FROM pull_request_history WHERE kind = ?1",
            [kind],
            |row| row.get(0),
        )
        .expect("query history count")
}

fn history_changed_at(store: &PullRequestStore, kind: &str) -> i64 {
    store
        .connection()
        .query_row(
            "SELECT changed_at_unix FROM pull_request_history WHERE kind = ?1 ORDER BY id DESC LIMIT 1",
            [kind],
            |row| row.get(0),
        )
        .expect("query history timestamp")
}

fn history_latest_new_json(store: &PullRequestStore, kind: &str) -> String {
    store
        .connection()
        .query_row(
            "SELECT new_json FROM pull_request_history WHERE kind = ?1 ORDER BY id DESC LIMIT 1",
            [kind],
            |row| row.get(0),
        )
        .expect("query history JSON")
}

fn scalar_string(connection: &rusqlite::Connection, query: &str) -> String {
    connection
        .query_row(query, [], |row| row.get(0))
        .expect("query string scalar")
}

fn scalar_i64(connection: &rusqlite::Connection, query: &str) -> i64 {
    connection
        .query_row(query, [], |row| row.get(0))
        .expect("query integer scalar")
}

struct TestWorkspace {
    root: PathBuf,
}

impl TestWorkspace {
    fn new() -> Self {
        let unique = NEXT_TEST_ID.fetch_add(1, Ordering::Relaxed);
        let root = env::temp_dir().join(format!("jx-test-{}-{unique}", std::process::id()));
        fs::create_dir_all(&root).expect("create workspace root");
        let settings = test_settings();
        pollster::block_on(Workspace::init_internal_git(
            &settings,
            &root,
            WorkspaceName::DEFAULT,
            gix::hash::Kind::Sha1,
        ))
        .expect("initialize jj workspace");
        Self { root }
    }

    fn path(&self) -> PathBuf {
        self.root.clone()
    }

    fn create_dir(&self, relative: &str) -> PathBuf {
        let path = self.root.join(relative);
        fs::create_dir_all(&path).expect("create directory");
        path
    }

    fn home_environment(&self) -> [(String, String); 1] {
        [("HOME".to_owned(), self.root.to_string_lossy().into_owned())]
    }

    fn write_file(&self, relative: &str, contents: &str) {
        let path = self.root.join(relative);
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).expect("create parent");
        }
        fs::write(path, contents).expect("write file");
    }

    fn write_git_config(&self, contents: &str) {
        for remote in test_config_remotes(contents) {
            let settings = test_settings();
            let store_factories = default_backend_factories();
            let working_copy_factories = default_working_copy_factories();
            let workspace = DefaultWorkspaceLoaderFactory
                .create(&self.root)
                .expect("open jj workspace")
                .load(&settings, &store_factories, &working_copy_factories)
                .expect("load jj workspace");
            let repo = pollster::block_on(workspace.repo_loader().load_at_head(None))
                .expect("load jj repo");
            let mut tx = repo.start_transaction();

            git::add_remote(
                tx.repo_mut(),
                RemoteName::new(&remote.name),
                &remote.url,
                None,
            )
            .expect("add remote");
            pollster::block_on(tx.commit(format!("arrange test remote {}", remote.name)))
                .expect("commit remote");
        }
    }
}

impl Drop for TestWorkspace {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.root);
    }
}
