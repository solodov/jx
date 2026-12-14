use super::*;
use chrono::{DateTime, TimeDelta};

#[test]
fn unclaimed_pickup_target_uses_exact_age_without_widening_review_cell() {
    let created_at = DateTime::from_timestamp(1_800_000_000, 0).unwrap();
    let deadline = created_at + TimeDelta::hours(4);
    for (now, expected, overdue) in [
        (deadline - TimeDelta::seconds(1), "Unc", false),
        (deadline, "Un!", true),
    ] {
        let (plain, lag) = unclaimed_review_cells(Some(created_at), false, "", now);
        assert_eq!(plain, expected);
        assert_eq!(lag.label, "4h");
        assert_eq!(lag.over_threshold, overdue);

        let (styled, lag) = unclaimed_review_cells(Some(created_at), true, DIM_STYLE, now);
        let inverse = if overdue { "\x1b[7m" } else { "" };
        assert_eq!(
            styled,
            format!("{BOLD_STYLE}{inverse}Unc{RESET_STYLE}{DIM_STYLE}")
        );
        assert_eq!(rendered_visible_width(&styled), 3);
        let lag_cell = render_review_lag_cell(&lag, REVIEW_LAG_WIDTH, true, "", false);
        assert_eq!(lag_cell.contains("\x1b[1m\x1b[31m"), overdue);
    }
}

#[test]
fn an_unclaimed_mr_without_a_timestamp_is_not_overdue() {
    let now = DateTime::from_timestamp(1_800_000_000, 0).unwrap();
    let (state, lag) = unclaimed_review_cells(None, false, "", now);
    assert_eq!(state, "Unc");
    assert!(!lag.over_threshold);
}
