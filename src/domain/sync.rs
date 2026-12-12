use super::*;

const STACK_CONTEXT_START: &str = "<!-- jx-stack:start -->";
const STACK_CONTEXT_END: &str = "<!-- jx-stack:end -->";

/// Builds the operator-facing report for a completed `jx fetch` mutation.
pub fn fetch_report(context: &RepositoryContext, outcome: FetchOutcome) -> FetchReport {
    FetchReport {
        repository: repository_summary(context),
        outcome,
    }
}

/// Builds the operator-facing report for a completed fetch-and-push synchronization.
pub fn sync_report(
    context: &RepositoryContext,
    fetch: FetchOutcome,
    advanced_trunk: Option<TrunkStateSummary>,
    push: SyncPushOutcome,
    pull_requests: Vec<PullRequestRecord>,
) -> SyncReport {
    let trunk = advanced_trunk.or_else(|| fetch.trunk.clone());
    SyncReport {
        repository: repository_summary(context),
        fetch,
        trunk,
        push: push.pushed,
        skipped_conflicted_bookmarks: push.skipped_conflicted_bookmarks,
        pull_requests,
    }
}

/// Updates PR descriptions and stack bases for pushed tracked bookmarks.
pub async fn sync_pull_requests(
    context: &RepositoryContext,
    push: &TrackedPushOutcome,
    stack_metadata: &StackMetadata,
    github: &dyn GitHubClient,
) -> Result<Vec<PullRequestRecord>, WorkflowError> {
    let mut seen = BTreeSet::new();
    let mut pull_requests = Vec::new();
    for bookmark in &push.bookmarks {
        if !seen.insert(bookmark.branch.as_str()) {
            continue;
        }

        let Some(pull_request) =
            sync_bookmark_pull_request(context, github, stack_metadata, bookmark.branch.as_str())
                .await?
        else {
            continue;
        };

        let pull_request = sync_pull_request_metadata(
            context,
            github,
            pull_request,
            bookmark.pull_request_description.as_deref(),
            bookmark.pull_request_base.as_deref(),
            stack_metadata,
        )
        .await?;
        pull_requests.push(pull_request);
    }

    Ok(pull_requests)
}

async fn sync_bookmark_pull_request(
    context: &RepositoryContext,
    github: &dyn GitHubClient,
    stack_metadata: &StackMetadata,
    branch: &str,
) -> Result<Option<PullRequestRecord>, WorkflowError> {
    let head = PullRequestHead::same_repository(&context.origin.github.owner, branch);
    if let Some(pull_request) = github
        .find_open_pull_request(&context.origin.github, &head)
        .await?
    {
        return Ok(Some(pull_request));
    }

    // Newly created PRs can lag behind head-branch search, and merged PRs no
    // longer appear in open-head lookups. Durable stack metadata gives stack
    // context sync a stable PR identity for both cases.
    let Some(number) = stack_metadata
        .nodes
        .iter()
        .find(|node| node.branch == branch)
        .and_then(|node| node.pull_request)
    else {
        return Ok(None);
    };

    Ok(github
        .find_pull_request_by_number(&context.origin.github, number)
        .await?
        .filter(|pull_request| pull_request.head_branch == branch))
}

async fn sync_pull_request_metadata(
    context: &RepositoryContext,
    github: &dyn GitHubClient,
    pull_request: PullRequestRecord,
    description: Option<&str>,
    base: Option<&str>,
    stack_metadata: &StackMetadata,
) -> Result<PullRequestRecord, WorkflowError> {
    let mut update = PullRequestUpdate::default();

    if let Some(description) = description {
        let (title, body) = pull_request_description_from_text(description)?;
        let description = pull_request_body_with_stack_context(
            &body,
            stack_metadata,
            &pull_request,
            &context.origin.github.https_url(),
        );
        if description != pull_request.body.as_deref().unwrap_or_default() {
            update.body = Some(description);
        }
        if pull_request.title != title {
            update.title = Some(title);
        }
    }

    if let Some(base) = base {
        // Merged PRs are included for stack context, but their historical base
        // should not move.
        if !pull_request.merged && pull_request.base_branch != base {
            update.base = Some(base.to_owned());
        }
    }

    if update.title.is_none() && update.body.is_none() && update.base.is_none() {
        return Ok(pull_request);
    }

    Ok(github
        .update_pull_request(&context.origin.github, pull_request.number, update)
        .await?)
}

/// Returns a PR body with generated stack context matching stack sync behavior.
pub fn pull_request_body_with_stack_context(
    body: &str,
    metadata: &StackMetadata,
    current: &PullRequestRecord,
    repository_url: &str,
) -> String {
    let block = render_pull_request_stack_context(metadata, current, |number| {
        format!("{repository_url}/pull/{number}")
    });
    replace_generated_stack_context(body, block.as_deref())
}

/// Retires an old managed block without overwriting edits made directly on the host.
/// After cleanup, the usual commit body remains the source for description updates.
pub(crate) fn pull_request_body_retiring_stack_context(
    desired: Option<&str>,
    existing: Option<&str>,
) -> Option<String> {
    existing.and_then(strip_generated_stack_blocks).or_else(|| {
        desired.map(|body| strip_generated_stack_blocks(body).unwrap_or_else(|| body.to_owned()))
    })
}

fn strip_generated_stack_blocks(body: &str) -> Option<String> {
    let mut authored = Vec::new();
    let mut authored_start = 0;
    let mut marker_start = None;
    let mut offset = 0;
    for line in body.split_inclusive('\n') {
        let end = offset + line.len();
        match line.trim_end_matches(['\r', '\n']) {
            STACK_CONTEXT_START => marker_start = Some(offset),
            STACK_CONTEXT_END => {
                if let Some(start) = marker_start.take() {
                    authored.push(&body[authored_start..start]);
                    authored_start = end;
                }
            }
            _ => {}
        }
        offset = end;
    }
    if authored.is_empty() {
        return None;
    }
    let tail = &body[authored_start..];
    authored.push(tail);
    let last = authored.len() - 1;
    Some(
        authored
            .into_iter()
            .enumerate()
            .map(|(index, text)| {
                let text = if index > 0 {
                    text.trim_start_matches(['\r', '\n'])
                } else {
                    text
                };
                if index < last {
                    text.trim_end_matches(['\r', '\n'])
                } else {
                    text
                }
            })
            .filter(|text| !text.is_empty())
            .collect::<Vec<_>>()
            .join("\n\n"),
    )
}

/// One authored or generated section of a pull-request description.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PullRequestDescriptionSection<'a> {
    /// Operator-authored Markdown outside generated stack-context markers.
    Authored(&'a str),
    /// Generated stack-context Markdown between jx marker comments.
    GeneratedStackContext(&'a str),
}

/// Splits a PR description so renderers can handle generated stack context separately.
pub fn pull_request_description_sections(
    description: &str,
) -> Vec<PullRequestDescriptionSection<'_>> {
    let mut sections = Vec::new();
    let mut cursor = 0;
    while let Some((outer, inner)) = generated_stack_context_ranges_from(description, cursor) {
        if outer.start > cursor {
            sections.push(PullRequestDescriptionSection::Authored(
                &description[cursor..outer.start],
            ));
        }
        sections.push(PullRequestDescriptionSection::GeneratedStackContext(
            &description[inner],
        ));
        cursor = outer.end;
    }

    if cursor < description.len() {
        sections.push(PullRequestDescriptionSection::Authored(
            &description[cursor..],
        ));
    }
    if sections.is_empty() {
        sections.push(PullRequestDescriptionSection::Authored(description));
    }
    sections
}

/// Renders the connected PR stack as a native Markdown list inside the managed body block.
fn render_pull_request_stack_context(
    metadata: &StackMetadata,
    current: &PullRequestRecord,
    request_url: impl Fn(u64) -> String,
) -> Option<String> {
    let snapshot = PullRequestStackSnapshot::from_metadata(
        metadata,
        std::slice::from_ref(&current.head_branch),
        std::slice::from_ref(current),
        PullRequestStackSelection::pull_request(current.number),
    );
    let component =
        snapshot.component_for_selection(PullRequestStackSelection::pull_request(current.number));
    if component.nodes.len() <= 1 {
        return None;
    }

    let mut output = String::from(STACK_CONTEXT_START);
    output.push_str("\n### Pull request stack\n\n");
    for row in component.rows() {
        output.push_str(&stack_context_row(row, &request_url));
        output.push('\n');
    }
    output.push('\n');
    output.push_str(STACK_CONTEXT_END);
    Some(output)
}

/// Keeps titles plain and separates navigation, current selection, and lifecycle state.
fn stack_context_row(row: PullRequestStackRow<'_>, request_url: &impl Fn(u64) -> String) -> String {
    let node = row.node;
    let title = escape_stack_context_title(node.display_title());
    let mut entry = match &node.pull_request {
        Some(pull_request) => {
            let link = stack_context_link(pull_request, request_url);
            if node.is_current {
                format!("**{link} — this PR** · {title}")
            } else {
                format!("{link} · {title}")
            }
        }
        None => title,
    };
    let state = if node.merged {
        " — *merged*"
    } else if node.pull_request.is_none() {
        " — *unpublished*"
    } else if node.draft {
        " — *draft*"
    } else {
        ""
    };
    entry.push_str(state);
    format!("{}- {entry}", "  ".repeat(row.depth))
}

/// Links only the PR number so long titles do not become large underlined targets.
fn stack_context_link(
    pull_request: &PullRequestStackPullRequest,
    request_url: &impl Fn(u64) -> String,
) -> String {
    let url = pull_request
        .url
        .clone()
        .unwrap_or_else(|| request_url(pull_request.number));
    format!("[#{}]({url})", pull_request.number)
}

/// Removes generated stack delimiter comments for renderers that should show only visible PR content.
pub fn pull_request_description_without_stack_context_markers(description: &str) -> String {
    if !description.contains(STACK_CONTEXT_START) && !description.contains(STACK_CONTEXT_END) {
        return description.to_owned();
    }

    let mut lines: Vec<&str> = Vec::new();
    for line in description.lines() {
        match line.trim() {
            STACK_CONTEXT_START => continue,
            STACK_CONTEXT_END => {
                if matches!(lines.last(), Some(previous) if previous.trim().is_empty()) {
                    lines.pop();
                }
            }
            _ => lines.push(line),
        }
    }

    lines.join("\n")
}

fn replace_generated_stack_context(body: &str, block: Option<&str>) -> String {
    let Some(range) = generated_stack_context_range(body) else {
        let Some(block) = block else {
            return body.to_owned();
        };
        if body.trim().is_empty() {
            return block.to_owned();
        }
        return format!("{}\n\n{block}", body.trim_end());
    };

    let prefix = body[..range.start].trim_end();
    let suffix = body[range.end..].trim_start_matches(['\r', '\n']);
    let mut result = String::new();
    if !prefix.is_empty() {
        result.push_str(prefix);
    }
    if let Some(block) = block {
        if !result.is_empty() {
            result.push_str("\n\n");
        }
        result.push_str(block);
    }
    if !suffix.is_empty() {
        if !result.is_empty() {
            result.push_str("\n\n");
        }
        result.push_str(suffix);
    }
    result
}

fn generated_stack_context_range(body: &str) -> Option<std::ops::Range<usize>> {
    generated_stack_context_ranges_from(body, 0).map(|(outer, _)| outer)
}

fn generated_stack_context_ranges_from(
    body: &str,
    offset: usize,
) -> Option<(std::ops::Range<usize>, std::ops::Range<usize>)> {
    let start = body[offset..].find(STACK_CONTEXT_START)? + offset;
    let after_start = start + STACK_CONTEXT_START.len();
    let end_start = body[after_start..].find(STACK_CONTEXT_END)? + after_start;
    let after_end = end_start + STACK_CONTEXT_END.len();
    Some((
        start..line_end_after(body, after_end),
        after_start..end_start,
    ))
}

fn line_end_after(value: &str, offset: usize) -> usize {
    match value[offset..].chars().next() {
        Some('\r') => offset + 1 + value[offset + 1..].starts_with('\n') as usize,
        Some('\n') => offset + 1,
        _ => offset,
    }
}

/// Treats titles as one line of literal text, not Markdown, HTML, or additional list items.
fn escape_stack_context_title(value: &str) -> String {
    let mut escaped = String::with_capacity(value.len());
    for ch in value.chars() {
        if matches!(ch, '\r' | '\n') {
            escaped.push(' ');
        } else {
            if ch.is_ascii_punctuation() {
                escaped.push('\\');
            }
            escaped.push(ch);
        }
    }
    escaped
}

/// Returns an error when callers choose to block on conflicts created by fetch.
pub fn ensure_fetch_is_pushable(outcome: &FetchOutcome) -> Result<(), WorkflowError> {
    let conflicted = outcome
        .rebased_commits
        .iter()
        .filter(|commit| commit.has_conflict)
        .map(|commit| commit.short_change_id.clone())
        .collect::<Vec<_>>();

    if conflicted.is_empty() {
        Ok(())
    } else {
        Err(WorkflowError::FetchConflicts {
            commits: conflicted.join(", "),
        })
    }
}
