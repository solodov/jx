use super::*;

#[test]
fn explicit_readiness_change_requires_an_open_request_owned_by_the_live_viewer() {
    assert_eq!(
        should_change_request_readiness(false, Some("someone"), "someone", true, false),
        Err(RequestReadinessError::NotOpen)
    );
    assert_eq!(
        should_change_request_readiness(true, Some("someone"), "different-user", true, false),
        Err(RequestReadinessError::NotAuthor)
    );
    assert_eq!(
        should_change_request_readiness(true, None, "someone", true, false),
        Err(RequestReadinessError::NotAuthor)
    );
    for desired in [true, false] {
        assert_eq!(
            should_change_request_readiness(true, Some("Someone"), "someone", !desired, desired),
            Ok(true)
        );
        assert_eq!(
            should_change_request_readiness(true, Some("someone"), "someone", desired, desired),
            Ok(false)
        );
    }
}
