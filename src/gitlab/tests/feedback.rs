use super::*;
use serde_json::json;

#[test]
fn failed_train_bridge_points_to_child_even_with_no_direct_job_failure() {
    let bridge: Bridge = serde_json::from_value(json!({
        "id": 18819031442u64, "name": "backend-unit-tests", "status": "failed", "web_url": "https://gitlab.com/org/repo/-/jobs/18819031442",
        "downstream_pipeline": {
            "id": 3177145968u64, "project_id": 36052373, "sha": "train-sha",
            "ref": "refs/merge-requests/14190/train", "status": "failed",
            "web_url": "https://gitlab.com/org/repo/-/pipelines/3177145968"
        }
    })).unwrap();
    let child = bridge.downstream_pipeline.unwrap();
    assert_eq!(child.key(), (36052373, 3177145968));
    assert_eq!(child.kind().label(), "Merge train");
}

#[test]
fn matrix_values_are_readable_without_guessing_the_dimension() {
    let feedback = Job {
        id: 5,
        name: "tests-unit-vitest: [3]".into(),
        status: "failed".into(),
        web_url: "url".into(),
    }
    .feedback(None);
    assert_eq!(feedback.name, "tests-unit-vitest: [3]");
    assert_eq!(
        feedback.display_name.as_deref(),
        Some("tests-unit-vitest (variant: 3)")
    );
}

#[test]
fn review_evidence_preserves_the_positioned_note_link_and_discussion_replies() {
    let discussions = serde_json::from_value(json!([
        {"notes": [
            {"id": 10, "body": "Automated message", "system": true, "resolvable": false},
            {"id": 11, "body": "Check this script", "system": false, "resolvable": true, "resolved": false,
             "position": {"position_type": "text", "new_path": "scripts/test.sh", "head_sha": "current-head", "new_line": 42}},
            {"id": 12, "body": "I can add that", "system": false, "resolvable": false}
        ]},
        {"notes": [
            {"id": 13, "body": "What used to go here?", "system": false, "resolvable": true, "resolved": false,
             "position": {"position_type": "text", "old_path": "old-name.sh", "new_path": "new-name.sh", "head_sha": "previous-head", "old_line": 9}}
        ]},
        {"notes": [
            {"id": 14, "body": "General question", "system": false, "resolvable": true, "resolved": false, "position": null}
        ]},
        {"notes": [
            {"id": 15, "body": "Already fixed", "system": false, "resolvable": true, "resolved": true}
        ]}
    ])).unwrap();
    let mr = "https://gitlab.com/group/project/-/merge_requests/42";
    let report = gitlab_review(discussions, mr, "current-head");

    assert_eq!(report.unresolved_threads, 3);
    let evidence = report.evidence.unwrap();
    assert_eq!(evidence.name, "review.md");
    let markdown = String::from_utf8(evidence.bytes).unwrap();
    assert!(markdown.contains(&format!(
        "## `scripts/test.sh:42`\n\nDiff head: `current-head`\n\n{mr}#note_11\n\nCheck this script\n\nI can add that"
    )));
    assert!(markdown.contains(&format!(
        "## `old-name.sh:9` (before change)\n\nDiff head: `previous-head` (not the current MR head; line numbers may have moved)\n\n{mr}#note_13"
    )));
    assert!(markdown.contains(&format!(
        "## Merge request discussion (no file location)\n\n{mr}#note_14\n\nGeneral question"
    )));
    assert!(!markdown.contains("Automated message"));
    assert!(!markdown.contains("Already fixed"));
}

#[test]
fn positions_prefer_new_lines_and_preserve_ranges_and_file_only_anchors() {
    for (position, expected) in [
        (
            json!({"old_path": "old.rs", "new_path": "new.rs", "old_line": 7, "new_line": 12}),
            "`new.rs:12`",
        ),
        (
            json!({"new_path": "new.rs", "new_line": 15, "line_range": {
                "start": {"new_line": 12}, "end": {"old_line": 10, "new_line": 15}
            }}),
            "`new.rs:12-15`",
        ),
        (
            json!({"old_path": "old.rs", "new_path": "new.rs", "line_range": {
                "start": {"old_line": 5}, "end": {"old_line": 7, "new_line": 12}
            }}),
            "`old.rs:5-7` (before change)",
        ),
        (
            json!({"old_path": "old.rs", "new_path": "new.rs", "line_range": {
                "start": {"old_line": 5}, "end": {"new_line": 12}
            }}),
            "`old.rs:5` (before change) to `new.rs:12`",
        ),
        (
            json!({"new_path": "new.rs", "new_line": 12, "line_range": {"start": null}}),
            "`new.rs:12`",
        ),
        (
            json!({"position_type": "file", "new_path": "new.rs"}),
            "`new.rs`",
        ),
    ] {
        let position: DiffPosition = serde_json::from_value(position).unwrap();
        assert_eq!(position.location().as_deref(), Some(expected));
    }
}
