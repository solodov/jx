use super::*;
use crate::domain::{FeedbackJob, FeedbackPipeline, FeedbackTarget};
use crate::repository::RequestRepository;

#[test]
fn no_revision_is_accepted_in_both_output_formats() {
    for args in [vec!["feedback"], vec!["feedback", "--format", "json"]] {
        let matches = feedback_command().try_get_matches_from(args).unwrap();
        assert!(FeedbackRequest::from_matches(&matches).revision.is_none());
    }
    let matches = feedback_command()
        .try_get_matches_from(["feedback", "1e84c200", "--format", "json"])
        .unwrap();
    let request = FeedbackRequest::from_matches(&matches);
    assert_eq!(request.revision.as_deref(), Some("1e84c200"));
    assert!(request.json);
}

#[test]
fn failed_merge_train_log_is_staged_under_requested_commit_and_rendered_under_train() {
    let temp = tempfile::tempdir().unwrap();
    let environment = RuntimeEnvironment::new(
        temp.path(),
        [("XDG_CACHE_HOME".into(), temp.path().display().to_string())],
    );
    let origin = HostedRepository {
        provider: LayoutProvider::GitLab,
        host: "gitlab.com".into(),
        owner: "org".into(),
        project: "subgroup/repo".into(),
    };
    let mut feedback = RequestFeedback::new(FeedbackTarget {
        repository: RequestRepository::from(&origin),
        number: 14190,
        head_sha: "1e84c200".into(),
    });
    feedback.pipelines = vec![
        FeedbackPipeline {
            kind: FeedbackPipelineKind::CommitPipeline,
            status: "passed".into(),
            sha: "1e84c200".into(),
            url: "commit-url".into(),
            jobs: vec![],
        },
        FeedbackPipeline {
            kind: FeedbackPipelineKind::MergeTrain,
            sha: "train-sha".into(),
            status: "failed".into(),
            url: "train-url".into(),
            jobs: vec![FeedbackJob {
                name: "tests-unit-vitest: [3]".into(),
                display_name: Some("Vitest unit tests (shard 3 of 6)".into()),
                url: Some("job-url".into()),
                log_unavailable: false,
                evidence: Some(FeedbackEvidence::text(
                    "job-18819053530.log".into(),
                    "assertion details".into(),
                )),
            }],
        },
    ];
    let report = stage_report(&environment, &origin, "1e84c200".into(), feedback).unwrap();
    let path = report.pipelines[1].failed_jobs[0].path.as_ref().unwrap();
    assert!(path.starts_with(
        temp.path()
            .join("jx/feedback/gitlab.com/org/subgroup/repo/1e84c200")
    ));
    assert_eq!(fs::read_to_string(path).unwrap(), "assertion details");
    assert_eq!(report.human(), format!("Merge request: !14190\nCommit pipeline: passed\nMerge train: failed\n  Vitest unit tests (shard 3 of 6)\n    {}\n", path.display()));
    let json = serde_json::to_value(&report).unwrap();
    assert_eq!(json["pipelines"][1]["sha"], "train-sha");
    assert_eq!(
        json["pipelines"][1]["failed_jobs"][0]["path"],
        path.to_str().unwrap()
    );
    assert!(!json.to_string().contains("assertion details"));
}
