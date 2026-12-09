use crate::domain::PrActionContext;

/// Terminal text and selection targets emitted together, with OSC8 links intact.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(in crate::commands) struct PullRequestTableFrame {
    pub(in crate::commands) text: String,
    pub(in crate::commands) rows: Vec<RenderedRequestRow>,
    line_count: usize,
}

/// A request's first output line and full target, even if its display text was clipped.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(in crate::commands) struct RenderedRequestRow {
    pub(in crate::commands) line: usize,
    pub(in crate::commands) target: PrActionContext,
}

impl PullRequestTableFrame {
    /// Appends an unselectable line without modifying its terminal escape sequences.
    pub(in crate::commands) fn push_line(&mut self, text: &str) {
        self.text.push_str(text);
        self.text.push('\n');
        self.line_count += 1 + text.bytes().filter(|byte| *byte == b'\n').count();
    }

    /// Records the target while emitting its row; branch-only rows have no request target.
    pub(in crate::commands) fn push_request_line(
        &mut self,
        text: &str,
        target: Option<PrActionContext>,
    ) {
        if let Some(target) = target {
            self.rows.push(RenderedRequestRow {
                line: self.line_count,
                target,
            });
        }
        self.push_line(text);
    }
}

#[cfg(test)]
#[path = "tests/pr_table.rs"]
mod tests;
