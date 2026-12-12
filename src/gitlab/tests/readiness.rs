use super::*;

#[test]
fn readiness_writes_only_the_title_marker_and_preserves_the_authored_title() {
    for (title, draft, expected) in [
        (
            "feat: Keep the convention",
            true,
            "Draft: feat: Keep the convention",
        ),
        (
            "Draft: fix: Keep the convention",
            false,
            "fix: Keep the convention",
        ),
    ] {
        let update = draft_state_update(title, draft).unwrap();
        assert_eq!(
            serde_json::to_value(update).unwrap(),
            serde_json::json!({"title": expected})
        );
    }
    assert_eq!(
        draft_state_update("Draft:", false),
        Err(RequestReadinessError::EmptyTitle)
    );
}
