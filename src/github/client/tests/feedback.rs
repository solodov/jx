use super::*;

#[test]
fn only_native_actions_job_links_are_used_to_resolve_logs() {
    assert_eq!(
        actions_job_id(
            "https://github.com/Org/Repo/actions/runs/5/job/7?x=1",
            "org/repo"
        ),
        Some(7)
    );
    assert_eq!(
        actions_job_id(
            "https://github.com/other/repo/actions/runs/5/job/7",
            "org/repo"
        ),
        None
    );
    assert_eq!(
        actions_job_id(
            "https://example.com/org/repo/actions/runs/5/job/7",
            "org/repo"
        ),
        None
    );
}

#[test]
fn failure_and_in_progress_are_not_rendered_as_passed() {
    assert!(check_state("timed_out") == CheckState::Failed);
    assert!(check_state("queued") == CheckState::Pending);
    assert!(check_state("cancelled") == CheckState::Canceled);
}
