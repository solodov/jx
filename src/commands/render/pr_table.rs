use super::*;
use crate::domain::PrActionContext;

/// Identifies a repository and checkout independently of its label in the table.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(in crate::commands) struct RequestCheckout {
    pub(in crate::commands) repository_url: String,
    pub(in crate::commands) root: Option<PathBuf>,
}

/// Request numbers are local to a repository. The URL in the checkout key includes the host.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(in crate::commands) struct RequestRowKey {
    pub(in crate::commands) checkout: RequestCheckout,
    pub(in crate::commands) number: u64,
}

/// A selectable request and its optional GitHub action capability.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(in crate::commands) struct RequestRowTarget {
    pub(in crate::commands) key: RequestRowKey,
    pub(in crate::commands) url: String,
    pub(in crate::commands) title: String,
    pub(in crate::commands) action_context: Option<PrActionContext>,
}

impl From<PrActionContext> for RequestRowTarget {
    fn from(context: PrActionContext) -> Self {
        Self {
            key: RequestRowKey {
                checkout: RequestCheckout {
                    repository_url: context.repository.https_url(),
                    root: context.repository_root.clone(),
                },
                number: context.pr_number,
            },
            url: context.pr_url.clone(),
            title: context.title.clone(),
            action_context: Some(context),
        }
    }
}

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
    pub(in crate::commands) target: RequestRowTarget,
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
        target: Option<RequestRowTarget>,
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
