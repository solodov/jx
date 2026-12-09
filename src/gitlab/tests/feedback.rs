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
