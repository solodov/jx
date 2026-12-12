use super::*;
use crate::domain::RequestRepository;

#[test]
fn frame_preserves_osc8_bytes_and_records_targets_without_parsing_display_text() {
    let target = context();
    let link = crate::commands::osc8_link(&target.pr_url, "#12");
    let row = format!("  {link} Chk Rev —    Title");
    let mut frame = PullRequestTableFrame::default();
    frame.push_repository_heading("repository header");
    frame.push_request_line(&row, Some(target.clone()));
    frame.push_line("");
    frame.push_line("  error: first line\nsecond line");
    frame.push_request_line("branch without PR", None);
    frame.push_request_line(
        "a clipped row with no visible PR number",
        Some(target.clone()),
    );
    assert_eq!(frame.text, format!("repository header\n{row}\n\n  error: first line\nsecond line\nbranch without PR\na clipped row with no visible PR number\n"));
    assert_eq!(frame.rows.len(), 2);
    assert_eq!(
        frame.rows[0],
        RenderedRequestRow {
            line: 1,
            target: target.clone()
        }
    );
    assert_eq!(frame.rows[1], RenderedRequestRow { line: 6, target });
    frame.push_line("");
    frame.push_repository_heading("next repository");
    assert_eq!(frame.repository_headings, [0, 8]);
    assert_eq!(frame.text.lines().nth(8), Some("next repository"));
}

fn context() -> PrActionContext {
    PrActionContext {
        repository: RequestRepository {
            host: "github.com".to_owned(),
            slug: "owner/repo".to_owned(),
        },
        repository_root: None,
        pr_number: 12,
        pr_url: "https://github.com/owner/repo/pull/12".to_owned(),
        title: "Full original title".to_owned(),
        branch: "topic/branch".to_owned(),
        base_branch: "main".to_owned(),
        head_oid: Some("head".to_owned()),
        local_commit_id: None,
        state: crate::repository::PrActionState::Open,
        scope: crate::repository::PrActionScope::Mine,
        local_change_id: None,
    }
}
