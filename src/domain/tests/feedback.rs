use super::*;

fn target(number: u64, head: &str) -> FeedbackTarget {
    FeedbackTarget {
        repository: RequestRepository {
            host: "github.com".into(),
            slug: "org/repo".into(),
        },
        number,
        head_sha: head.into(),
    }
}

#[test]
fn unique_head_wins_but_ambiguous_and_unpublished_revisions_are_not_guessed() {
    assert_eq!(
        FeedbackTarget::select(vec![target(1, "older"), target(2, "sha")], "sha")
            .unwrap()
            .number,
        2
    );
    let error =
        FeedbackTarget::select(vec![target(2, "sha"), target(3, "sha")], "sha").unwrap_err();
    assert!(error.contains("/pull/2"));
    assert!(error.contains("/pull/3"));
    assert!(FeedbackTarget::select(vec![], "sha")
        .unwrap_err()
        .contains("published"));
}

#[test]
fn evidence_reports_truncation_only_when_bytes_were_omitted() {
    let mut log = FeedbackEvidence::new("job.log".into());
    assert!(log.append(&vec![b'a'; MAX_EVIDENCE_BYTES]));
    assert!(!log.truncated);
    assert!(!log.append(b"more"));
    assert!(log.truncated);
    assert_eq!(log.bytes.len(), MAX_EVIDENCE_BYTES);
}
