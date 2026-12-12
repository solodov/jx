use super::*;
use crate::{
    domain::{PrActionContext, PrActionKey},
    repository::DashboardCommand,
};

/// Selection follows a request across refreshes, including when IDs overlap across hosts or clones.
#[derive(Default)]
pub(super) struct DashboardNavigation {
    target: Option<SelectionKey>,
    index: usize,
    repository_index: usize,
    pub(super) selected_line: Option<usize>,
    pub(super) scroll_top: usize,
}

struct SelectionKey {
    request: PrActionKey,
    checkout: Option<PathBuf>,
}

impl SelectionKey {
    fn same_checkout(&self, request: &PrActionContext) -> bool {
        self.request.repository == request.repository && self.checkout == request.repository_root
    }
}

impl DashboardNavigation {
    /// Falls back within the selected repository and checkout before moving to another group.
    pub(super) fn reconcile(&mut self, frame: Option<&PullRequestTableFrame>) {
        let Some(frame) = frame.filter(|frame| !frame.rows.is_empty()) else {
            *self = Self::default();
            return;
        };
        let retained = self.target.as_ref().and_then(|key| {
            frame.rows.iter().position(|row| {
                row.target.pr_number == key.request.number && key.same_checkout(&row.target)
            })
        });
        let index = retained
            .or_else(|| self.repository_fallback_index(frame))
            .unwrap_or(self.index)
            .min(frame.rows.len() - 1);
        self.select(frame, index);
    }

    pub(super) fn selected<'a>(
        &self,
        frame: &'a PullRequestTableFrame,
    ) -> Option<&'a PrActionContext> {
        frame.rows.get(self.index).map(|row| &row.target)
    }

    /// Applies resolved navigation without knowing which key or sequence invoked it.
    pub(super) fn handle_command(
        &mut self,
        command: DashboardCommand,
        frame: &PullRequestTableFrame,
        height: usize,
    ) {
        if frame.rows.is_empty() {
            return;
        }
        let last = frame.rows.len() - 1;
        let heading_uses_row = height > 1
            && frame
                .repository_headings
                .first()
                .is_some_and(|&line| line <= self.scroll_top);
        let page_rows = height.saturating_sub(usize::from(heading_uses_row)).max(1);
        let index = match command {
            DashboardCommand::Up => self.index.saturating_sub(1),
            DashboardCommand::Down => self.index.saturating_add(1).min(last),
            DashboardCommand::PageUp => self.index.saturating_sub(page_rows),
            DashboardCommand::PageDown => self.index.saturating_add(page_rows).min(last),
            DashboardCommand::First => 0,
            DashboardCommand::Last => last,
            _ => return,
        };
        self.select(frame, index);
    }

    /// Retains both table-wide and repository-local positions for the next refresh.
    fn select(&mut self, frame: &PullRequestTableFrame, index: usize) {
        let row = &frame.rows[index];
        let key = SelectionKey {
            request: row.target.key(),
            checkout: row.target.repository_root.clone(),
        };
        self.index = index;
        self.repository_index = frame.rows[..index]
            .iter()
            .filter(|candidate| key.same_checkout(&candidate.target))
            .count();
        self.target = Some(key);
        self.selected_line = Some(row.line);
    }

    /// Keeps the group's ordinal, clamping to its last row when the selected tail disappears.
    fn repository_fallback_index(&self, frame: &PullRequestTableFrame) -> Option<usize> {
        let target = self.target.as_ref()?;
        frame
            .rows
            .iter()
            .enumerate()
            .filter(|(_, row)| target.same_checkout(&row.target))
            .take(self.repository_index.saturating_add(1))
            .last()
            .map(|(index, _)| index)
    }

    /// Keeps the selected row visible beneath the heading for the top repository section.
    pub(super) fn viewport(
        &mut self,
        frame: &PullRequestTableFrame,
        height: usize,
    ) -> (String, Option<usize>) {
        if height == 0 {
            return (String::new(), None);
        }
        let lines = frame.text.lines().collect::<Vec<_>>();
        let headings = &frame.repository_headings;
        let pinned = |top| pinned_heading(headings, &lines, top, height);
        let skip_separator = |top: usize| {
            if height > 1 && is_repository_separator(headings, &lines, top) {
                top + 1
            } else {
                top
            }
        };
        let ordinary_max_top = lines.len().saturating_sub(height);
        let max_top =
            skip_separator(ordinary_max_top + usize::from(pinned(ordinary_max_top).is_some()));
        let selected = self.selected_line;
        let mut top = self.scroll_top.min(max_top);
        if let Some(line) = selected {
            top = top.clamp(line.saturating_add(1).saturating_sub(height), line);
            // If the pinned heading would hide the selected bottom row, advance once.
            if pinned(top).is_some() && line - top == height - 1 {
                top += 1;
            }
        }
        // Prefer a heading at the top to a full page with a leading blank.
        top = skip_separator(top);
        self.scroll_top = top;
        let heading = pinned(top);
        let reserved = usize::from(heading.is_some());
        let marker = selected
            .and_then(|line| line.checked_sub(top))
            .map(|row| row + reserved)
            .filter(|row| *row < height);
        let output = heading
            .map(|line| lines[line])
            .into_iter()
            .chain(lines.into_iter().skip(top).take(height - reserved))
            .collect::<Vec<_>>()
            .join("\n");
        (output, marker)
    }
}

/// Finds the heading above the viewport, excluding a separator before a new section.
fn pinned_heading(headings: &[usize], lines: &[&str], top: usize, height: usize) -> Option<usize> {
    if height < 2 {
        return None;
    }
    let next = headings.partition_point(|&line| line < top);
    if headings.get(next) == Some(&top) || is_repository_separator(headings, lines, top) {
        return None;
    }
    next.checked_sub(1).map(|previous| headings[previous])
}

fn is_repository_separator(headings: &[usize], lines: &[&str], line: usize) -> bool {
    lines.get(line) == Some(&"") && headings.binary_search(&(line + 1)).is_ok()
}

#[cfg(test)]
#[path = "tests/navigation.rs"]
mod tests;
