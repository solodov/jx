use super::*;

/// Adds workspace headers and status notes around the shared commit content.
pub(in crate::commands) fn render_workspace_status(
    status: &WorkspaceStatus,
    current_dir: &Path,
    output: OutputMode,
) -> Result<String, JjError> {
    let mut blocks = Vec::new();
    if !status.commit_lines.is_empty() {
        blocks.push(status.commit_lines.join("\n"));
    }
    let content = render_commit_content(
        &status.description,
        &status.change_lines,
        current_dir,
        output,
    )?;
    if !content.is_empty() {
        blocks.push(content);
    }
    if !status.extra_lines.is_empty() {
        blocks.push(status.extra_lines.join("\n"));
    }
    if blocks.is_empty() {
        Ok(String::new())
    } else {
        Ok(format!("{}\n", blocks.join("\n\n")))
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(in crate::commands) struct GlobalStatusEntry {
    pub(in crate::commands) key: Option<String>,
    pub(in crate::commands) root: PathBuf,
    pub(in crate::commands) display_root: String,
    pub(in crate::commands) repository: Option<RequestRepository>,
    pub(in crate::commands) result: Result<StatusReport, String>,
}

pub(in crate::commands) fn render_status(
    report: &StatusReport,
    current_dir: &Path,
    color: bool,
) -> Result<String, JjError> {
    render_linked_output(current_dir, color, |formatter| {
        write_status(formatter, report)
    })
}

pub(in crate::commands) fn render_status_json(entries: &[GlobalStatusEntry]) -> String {
    let output = RemoteStatusJson {
        command: "remote-status",
        version: 1,
        repositories: sorted_global_status_entries(entries)
            .into_iter()
            .map(RemoteStatusRepositoryJson::from)
            .collect(),
    };
    let mut rendered = serde_json::to_string_pretty(&output)
        .expect("remote-status JSON contains only serializable values");
    rendered.push('\n');
    rendered
}

#[derive(serde::Serialize)]
struct RemoteStatusJson {
    command: &'static str,
    version: u8,
    repositories: Vec<RemoteStatusRepositoryJson>,
}

#[derive(serde::Serialize)]
#[serde(rename_all = "camelCase")]
struct RemoteStatusRepositoryJson {
    #[serde(skip_serializing_if = "Option::is_none")]
    key: Option<String>,
    root: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    repository: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    url: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    provider: Option<&'static str>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    remotes: Vec<RemoteStatusRemoteJson>,
    #[serde(skip_serializing_if = "Option::is_none")]
    fork: Option<RemoteStatusForkJson>,
    #[serde(skip_serializing_if = "Option::is_none")]
    error: Option<String>,
}

impl From<&GlobalStatusEntry> for RemoteStatusRepositoryJson {
    fn from(entry: &GlobalStatusEntry) -> Self {
        let remotes = entry
            .result
            .as_ref()
            .map(|report| {
                sorted_remote_statuses(report)
                    .into_iter()
                    .map(RemoteStatusRemoteJson::from)
                    .collect()
            })
            .unwrap_or_default();
        Self {
            key: entry.key.clone(),
            root: entry.root.display().to_string(),
            repository: entry
                .repository
                .as_ref()
                .map(|repository| repository.slug.clone()),
            url: entry.repository.as_ref().map(RequestRepository::https_url),
            provider: entry
                .repository
                .as_ref()
                .filter(|repository| repository.host == crate::repository::GITLAB_COM)
                .map(|_| "gitlab"),
            remotes,
            fork: entry
                .result
                .as_ref()
                .ok()
                .and_then(|report| report.fork.as_ref())
                .map(RemoteStatusForkJson::from),
            error: entry.result.as_ref().err().cloned(),
        }
    }
}

#[derive(serde::Serialize)]
#[serde(rename_all = "camelCase")]
struct RemoteStatusForkJson {
    source_repository: String,
    source_url: String,
    source_branch: String,
    fork_repository: String,
    fork_url: String,
    fork_branch: String,
    state: &'static str,
    source_ahead_by: i64,
    fork_ahead_by: i64,
}

impl From<&ForkStatusReport> for RemoteStatusForkJson {
    fn from(fork: &ForkStatusReport) -> Self {
        Self {
            source_repository: fork.source.slug(),
            source_url: fork.source.https_url(),
            source_branch: fork.source_branch.clone(),
            fork_repository: fork.fork.slug(),
            fork_url: fork.fork.https_url(),
            fork_branch: fork.fork_branch.clone(),
            state: fork.comparison.label(),
            source_ahead_by: fork.comparison.source_ahead_by,
            fork_ahead_by: fork.comparison.fork_ahead_by,
        }
    }
}

#[derive(serde::Serialize)]
#[serde(rename_all = "camelCase")]
struct RemoteStatusRemoteJson {
    name: String,
    url: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    github_url: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    repository_url: Option<String>,
    branch: String,
    local_trunk_sha: String,
    local_trunk_short_sha: String,
    local_ahead_by: i64,
    state: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    github_ahead_by: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    github_behind_by: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    remote_ahead_by: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    remote_behind_by: Option<i64>,
    counts_exact: bool,
}

impl From<&RemoteStatusReport> for RemoteStatusRemoteJson {
    fn from(remote: &RemoteStatusReport) -> Self {
        let github = remote.repository.host == "github.com";
        Self {
            name: remote.name.clone(),
            url: remote.url.clone(),
            github_url: github.then(|| remote.repository.https_url()),
            repository_url: (!github).then(|| remote.repository.https_url()),
            branch: remote.branch.clone(),
            local_trunk_sha: remote.local_trunk_sha.clone(),
            local_trunk_short_sha: remote.local_trunk_short_sha.clone(),
            local_ahead_by: remote.local_ahead_by,
            state: if github {
                remote.comparison.github_label()
            } else {
                remote.comparison.label()
            },
            github_ahead_by: github.then_some(remote.comparison.remote_ahead_by),
            github_behind_by: github.then_some(remote.comparison.remote_behind_by),
            remote_ahead_by: (!github).then_some(remote.comparison.remote_ahead_by),
            remote_behind_by: (!github).then_some(remote.comparison.remote_behind_by),
            counts_exact: remote.comparison.counts_exact,
        }
    }
}

pub(in crate::commands) fn render_global_status(
    entries: &[GlobalStatusEntry],
    total_repositories: usize,
    current_dir: &Path,
    color: bool,
) -> Result<String, JjError> {
    let groups = global_status_groups(entries, total_repositories);
    let _ = (current_dir, color);
    Ok(render_plain_output(|formatter| {
        writeln!(
            formatter,
            "Remote status: {} checked, {}",
            repository_count(total_repositories),
            attention_count(groups.attention_repositories)
        )?;

        let label_width = groups.label_width();
        write_global_status_section(
            formatter,
            "Pull needed: GitHub has new commits",
            &groups.pull_needed,
            label_width,
        )?;
        write_global_status_section(
            formatter,
            "Push needed: local commits are unpublished",
            &groups.push_needed,
            label_width,
        )?;
        write_global_status_section(
            formatter,
            "Diverged: pull and push needed",
            &groups.diverged,
            label_width,
        )?;
        write_global_status_section(
            formatter,
            "Fork behind source:",
            &groups.fork_behind,
            label_width,
        )?;
        write_global_status_section(
            formatter,
            "Fork ahead of source:",
            &groups.fork_ahead,
            label_width,
        )?;
        write_global_status_section(
            formatter,
            "Fork diverged from source:",
            &groups.fork_diverged,
            label_width,
        )?;
        write_global_status_section(
            formatter,
            "Setup needed:",
            &groups.setup_needed,
            label_width,
        )?;

        if groups.synced_repositories > 0 {
            writeln!(formatter)?;
            writeln!(
                formatter,
                "Synced: {}",
                repository_count(groups.synced_repositories)
            )?;
        }
        Ok(())
    }))
}

#[derive(Debug, Default)]
struct GlobalStatusGroups {
    pull_needed: Vec<GlobalStatusRow>,
    push_needed: Vec<GlobalStatusRow>,
    diverged: Vec<GlobalStatusRow>,
    fork_behind: Vec<GlobalStatusRow>,
    fork_ahead: Vec<GlobalStatusRow>,
    fork_diverged: Vec<GlobalStatusRow>,
    setup_needed: Vec<GlobalStatusRow>,
    attention_repositories: usize,
    synced_repositories: usize,
}

impl GlobalStatusGroups {
    fn label_width(&self) -> usize {
        self.pull_needed
            .iter()
            .chain(&self.push_needed)
            .chain(&self.diverged)
            .chain(&self.fork_behind)
            .chain(&self.fork_ahead)
            .chain(&self.fork_diverged)
            .chain(&self.setup_needed)
            .map(|row| row.label.len())
            .max()
            .unwrap_or(0)
    }
}

#[derive(Debug)]
struct GlobalStatusRow {
    label: String,
    detail: String,
}

fn global_status_groups(
    entries: &[GlobalStatusEntry],
    total_repositories: usize,
) -> GlobalStatusGroups {
    let mut groups = GlobalStatusGroups::default();

    for entry in sorted_global_status_entries(entries) {
        match &entry.result {
            Ok(report) => {
                let before = groups.changed_row_count();
                push_global_status_rows(&mut groups, entry, report);
                if groups.changed_row_count() > before {
                    groups.attention_repositories += 1;
                }
            }
            Err(message) => {
                groups.attention_repositories += 1;
                groups.setup_needed.push(GlobalStatusRow {
                    label: entry.display_root.clone(),
                    detail: message.clone(),
                });
            }
        }
    }

    groups.synced_repositories = total_repositories.saturating_sub(groups.attention_repositories);
    groups
}

impl GlobalStatusGroups {
    fn changed_row_count(&self) -> usize {
        self.pull_needed.len()
            + self.push_needed.len()
            + self.diverged.len()
            + self.fork_behind.len()
            + self.fork_ahead.len()
            + self.fork_diverged.len()
    }
}

fn push_global_status_rows(
    groups: &mut GlobalStatusGroups,
    entry: &GlobalStatusEntry,
    report: &StatusReport,
) {
    let remotes = sorted_remote_statuses(report);
    let show_remote_name = remotes.len() > 1;
    for remote in remotes {
        let counts = remote_status_counts(remote);
        let label = global_status_remote_label(entry, remote, show_remote_name);
        match (counts.pull > 0, counts.push > 0) {
            (true, false) => groups.pull_needed.push(GlobalStatusRow {
                label,
                detail: format!("{} to pull", commit_count_i64(counts.pull)),
            }),
            (false, true) => groups.push_needed.push(GlobalStatusRow {
                label,
                detail: format!("{} to push", commit_count_i64(counts.push)),
            }),
            (true, true) => groups.diverged.push(GlobalStatusRow {
                label,
                detail: format!(
                    "pull {}, push {}",
                    commit_count_i64(counts.pull),
                    commit_count_i64(counts.push)
                ),
            }),
            (false, false) => {}
        }
    }

    if let Some(fork) = &report.fork {
        push_global_fork_status_row(groups, entry, fork);
    }
}

fn push_global_fork_status_row(
    groups: &mut GlobalStatusGroups,
    entry: &GlobalStatusEntry,
    fork: &ForkStatusReport,
) {
    let label = entry.display_root.clone();
    match fork.comparison.state {
        ForkStatusState::SourceAhead => groups.fork_behind.push(GlobalStatusRow {
            label,
            detail: format!(
                "{} has {}",
                source_branch_label(fork),
                new_commit_count(fork.comparison.source_ahead_by)
            ),
        }),
        ForkStatusState::ForkAhead => groups.fork_ahead.push(GlobalStatusRow {
            label,
            detail: format!(
                "fork has {} not in {}",
                commit_count_i64(fork.comparison.fork_ahead_by),
                source_branch_label(fork)
            ),
        }),
        ForkStatusState::Diverged => groups.fork_diverged.push(GlobalStatusRow {
            label,
            detail: format!(
                "{} has {}, fork has {}",
                source_branch_label(fork),
                new_commit_count(fork.comparison.source_ahead_by),
                commit_count_i64(fork.comparison.fork_ahead_by)
            ),
        }),
        ForkStatusState::Synced => {}
    }
}

fn global_status_remote_label(
    entry: &GlobalStatusEntry,
    remote: &RemoteStatusReport,
    show_remote_name: bool,
) -> String {
    if show_remote_name || remote.name != "origin" {
        format!("{} ({})", entry.display_root, remote.name)
    } else {
        entry.display_root.clone()
    }
}

fn write_global_status_section(
    formatter: &mut dyn Formatter,
    title: &str,
    rows: &[GlobalStatusRow],
    label_width: usize,
) -> io::Result<()> {
    if rows.is_empty() {
        return Ok(());
    }

    writeln!(formatter)?;
    writeln!(formatter, "{title}")?;
    for row in rows {
        writeln!(
            formatter,
            "  {label:<label_width$}  {detail}",
            label = row.label.as_str(),
            detail = row.detail.as_str()
        )?;
    }
    Ok(())
}

fn repository_count(count: usize) -> String {
    let noun = if count == 1 {
        "repository"
    } else {
        "repositories"
    };
    format!("{count} {noun}")
}

fn attention_count(count: usize) -> String {
    if count == 1 {
        "1 needs attention".to_owned()
    } else {
        format!("{count} need attention")
    }
}

fn sorted_global_status_entries(entries: &[GlobalStatusEntry]) -> Vec<&GlobalStatusEntry> {
    let mut sorted = entries.iter().collect::<Vec<_>>();
    sorted.sort_by_key(|entry| entry.root.clone());
    sorted
}

fn sorted_remote_statuses(report: &StatusReport) -> Vec<&RemoteStatusReport> {
    let mut remotes = report.remotes.iter().collect::<Vec<_>>();
    remotes.sort_by(|left, right| {
        (
            &left.name,
            &left.branch,
            &left.repository.host,
            &left.repository.slug,
            &left.url,
        )
            .cmp(&(
                &right.name,
                &right.branch,
                &right.repository.host,
                &right.repository.slug,
                &right.url,
            ))
    });
    remotes
}

pub(in crate::commands) fn write_status(
    formatter: &mut dyn Formatter,
    report: &StatusReport,
) -> io::Result<()> {
    for remote in sorted_remote_statuses(report) {
        write_remote_status(formatter, remote)?;
    }
    if let Some(fork) = &report.fork {
        write_fork_status(formatter, fork)?;
    }
    Ok(())
}

pub(in crate::commands) fn bookmark_action_summary(action: BookmarkAction) -> &'static str {
    match action {
        BookmarkAction::Create => "will create",
        BookmarkAction::Reuse => "exists",
    }
}

pub(in crate::commands) fn pull_request_action(action: PullRequestAction) -> &'static str {
    match action {
        PullRequestAction::Created => "Created",
        PullRequestAction::Updated => "Updated",
    }
}

pub(in crate::commands) fn write_remote_status(
    formatter: &mut dyn Formatter,
    remote: &domain::RemoteStatusReport,
) -> io::Result<()> {
    write!(formatter, "remote: {} (", remote.name)?;
    let repository_url = remote.repository.https_url();
    let url = if remote.repository.host == crate::repository::GITLAB_COM {
        gitlab_branch_url(&repository_url, &remote.branch)
    } else {
        branch_url(&repository_url, &remote.branch)
    };
    write_osc8_link(formatter, &url, &remote.url)?;
    writeln!(formatter, "), {}", render_status_delta(remote))
}

pub(in crate::commands) fn render_status_delta(remote: &domain::RemoteStatusReport) -> String {
    let counts = remote_status_counts(remote);
    match (counts.pull > 0, counts.push > 0) {
        (true, false) => {
            let host = if remote.repository.host == crate::repository::GITLAB_COM {
                "GitLab"
            } else {
                "GitHub"
            };
            format!("pull needed: {host} has {}", new_commit_count(counts.pull))
        }
        (false, true) => format!(
            "push needed: local has {}",
            unpublished_commit_count(counts.push)
        ),
        (true, true) => format!(
            "diverged: pull {}, push {}",
            commit_count_i64(counts.pull),
            commit_count_i64(counts.push)
        ),
        (false, false) => "synced".to_owned(),
    }
}

pub(in crate::commands) fn write_fork_status(
    formatter: &mut dyn Formatter,
    fork: &domain::ForkStatusReport,
) -> io::Result<()> {
    write!(formatter, "fork: ")?;
    write_osc8_link(
        formatter,
        &branch_url(&fork.fork.https_url(), &fork.fork_branch),
        &fork_branch_label(fork),
    )?;
    write!(formatter, " vs source ")?;
    write_osc8_link(
        formatter,
        &branch_url(&fork.source.https_url(), &fork.source_branch),
        &source_branch_label(fork),
    )?;
    writeln!(formatter, ", {}", render_fork_status_delta(fork))
}

pub(in crate::commands) fn render_fork_status_delta(fork: &domain::ForkStatusReport) -> String {
    match fork.comparison.state {
        ForkStatusState::SourceAhead => format!(
            "source has {}",
            new_commit_count(fork.comparison.source_ahead_by)
        ),
        ForkStatusState::ForkAhead => format!(
            "fork has {} not in source",
            commit_count_i64(fork.comparison.fork_ahead_by)
        ),
        ForkStatusState::Diverged => format!(
            "diverged: source has {}, fork has {}",
            new_commit_count(fork.comparison.source_ahead_by),
            commit_count_i64(fork.comparison.fork_ahead_by)
        ),
        ForkStatusState::Synced => "synced with source".to_owned(),
    }
}

fn fork_branch_label(fork: &domain::ForkStatusReport) -> String {
    format!("{}/{}", fork.fork.slug(), fork.fork_branch)
}

fn source_branch_label(fork: &domain::ForkStatusReport) -> String {
    format!("{}/{}", fork.source.slug(), fork.source_branch)
}

#[derive(Debug, Clone, Copy)]
struct RemoteStatusCounts {
    pull: i64,
    push: i64,
}

fn remote_status_counts(remote: &domain::RemoteStatusReport) -> RemoteStatusCounts {
    RemoteStatusCounts {
        pull: remote.comparison.remote_ahead_by,
        push: remote.comparison.remote_behind_by + remote.local_ahead_by,
    }
}

pub(in crate::commands) fn commit_count_i64(count: i64) -> String {
    let noun = if count == 1 { "commit" } else { "commits" };
    format!("{count} {noun}")
}

pub(in crate::commands) fn local_change_count_i64(count: i64) -> String {
    let noun = if count == 1 {
        "local change"
    } else {
        "local changes"
    };
    format!("{count} {noun}")
}

pub(in crate::commands) fn new_commit_count(count: i64) -> String {
    let noun = if count == 1 {
        "new commit"
    } else {
        "new commits"
    };
    format!("{count} {noun}")
}

pub(in crate::commands) fn unpublished_commit_count(count: i64) -> String {
    let noun = if count == 1 {
        "unpublished commit"
    } else {
        "unpublished commits"
    };
    format!("{count} {noun}")
}

pub(in crate::commands) fn branch_url(repository_url: &str, branch: &str) -> String {
    format!("{repository_url}/tree/{branch}")
}

pub(in crate::commands) fn bookmark_pull_request_url(
    repository_url: &str,
    bookmark: &str,
) -> String {
    let query = url_query_encode(&format!("is:pr head:{bookmark}"));
    format!("{repository_url}/pulls?q={query}")
}

pub(in crate::commands) fn linked_pull_request_text(
    repository_url: &str,
    pull_request: &PullRequestRecord,
) -> String {
    osc8_link(
        &pull_request_url(repository_url, pull_request),
        &format!("#{}", pull_request.number),
    )
}

pub(in crate::commands) fn url_query_encode(value: &str) -> String {
    let mut encoded = String::with_capacity(value.len());
    for byte in value.bytes() {
        match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                encoded.push(byte as char);
            }
            b' ' => encoded.push('+'),
            _ => encoded.push_str(&format!("%{byte:02X}")),
        }
    }
    encoded
}

pub(in crate::commands) fn osc8_link(uri: &str, label: &str) -> String {
    format!("\x1b]8;;{uri}\x1b\\{label}\x1b]8;;\x1b\\")
}
