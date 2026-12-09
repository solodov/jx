use super::*;
use crate::gitlab::{
    GitLabApprovals, GitLabError, GitLabMergeRequest, GitLabMergeRequestStatus,
    GitLabStackStatusApi, GitLabUser, API_HOST,
};

/// Read-only facts for the active and locally recorded merge requests in one project.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct GitLabStackStatusReport {
    pub(crate) project: String,
    pub(crate) url: String,
    pub(crate) rows: Vec<GitLabStackStatusRow>,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct GitLabStackStatusRow {
    pub(crate) iid: u64,
    pub(crate) title: String,
    pub(crate) branch: String,
    pub(crate) target_branch: String,
    pub(crate) url: String,
    pub(crate) depth: usize,
    pub(crate) lifecycle: &'static str,
    pub(crate) pipeline_status: Option<String>,
    pub(crate) approvals: Option<GitLabApprovals>,
    #[serde(skip)]
    pub(crate) reviewers: Vec<GitLabUser>,
    #[serde(skip)]
    pub(crate) author: Option<GitLabUser>,
    #[serde(skip)]
    pub(crate) parent_branch: Option<String>,
    #[serde(skip)]
    pub(crate) head_oid: Option<String>,
    #[serde(skip)]
    pub(crate) created_at: Option<String>,
    pub(crate) merge_status: Option<String>,
}

/// Refreshes authored and saved MRs, preserving stack edges without writing local metadata.
pub(crate) async fn gitlab_stack_status(
    project: &str,
    metadata: &StackMetadata,
    api: &dyn GitLabStackStatusApi,
) -> Result<GitLabStackStatusReport, GitLabError> {
    let url = format!("https://{API_HOST}/{project}");
    let authored = api.authored_open_merge_requests(project).await?;
    let mut records = authored
        .iter()
        .filter(|request| request.state == "opened" && is_same_project(request))
        .map(|request| pull_request_record(&url, request))
        .collect::<Vec<_>>();
    let mut ids = records
        .iter()
        .map(|request| (request.number, request.head_branch.clone()))
        .collect::<BTreeMap<_, _>>();
    let mut seen_branches = records
        .iter()
        .map(|request| request.head_branch.clone())
        .collect::<BTreeSet<_>>();
    let mut saved = metadata.clone();
    saved.nodes.retain(|node| {
        node.pull_request.is_some_and(|iid| {
            node.url
                .as_deref()
                .is_none_or(|node_url| node_url == merge_request_link(&url, iid))
        })
    });
    for node in &saved.nodes {
        let Some(iid) = node.pull_request else {
            continue;
        };
        if seen_branches.insert(node.branch.clone()) {
            ids.entry(iid).or_insert_with(|| node.branch.clone());
        }
    }

    let mut statuses = BTreeMap::new();
    for (iid, branch) in ids {
        let Some(status) = api
            .merge_request_status(project, iid)
            .await?
            .filter(|status| {
                let request = &status.merge_request;
                request.iid == iid && request.source_branch == branch && is_same_project(request)
            })
        else {
            continue;
        };
        let approvals = if status.merge_request.state == "opened" {
            api.merge_request_approvals(project, iid).await?
        } else {
            None
        };

        records.retain(|request| request.number != iid);
        records.push(pull_request_record(&url, &status.merge_request));
        statuses.insert(iid, (status, approvals));
    }

    let effective_metadata = upsert_stack_metadata_pull_requests(&records, &saved);
    let snapshot = PullRequestStackSnapshot::from_metadata(
        &effective_metadata,
        &[],
        &[],
        PullRequestStackSelection::default(),
    );
    let rows = snapshot
        .rows_oldest_first()
        .into_iter()
        .filter_map(|row| {
            let iid = row.node.pull_request_number()?;
            let (status, approvals) = statuses
                .get(&iid)
                .map_or((None, None), |(status, approvals)| {
                    (Some(status), approvals.clone())
                });
            Some(GitLabStackStatusRow {
                iid,
                title: row.node.title.clone(),
                branch: row.node.branch.clone(),
                target_branch: row.node.base_branch.clone(),
                url: merge_request_link(&url, iid),
                depth: row.depth,
                lifecycle: lifecycle(status),
                pipeline_status: status
                    .and_then(|status| status.head_pipeline.as_ref())
                    .map(|pipeline| pipeline.status.clone()),
                approvals,
                reviewers: status
                    .map(|status| status.reviewers.clone())
                    .unwrap_or_default(),
                author: status.and_then(|status| status.author.clone()),
                parent_branch: row.node.parent_branch.clone(),
                head_oid: status.and_then(|status| status.sha.clone()),
                created_at: status.and_then(|status| status.created_at.clone()),
                merge_status: status.and_then(|status| status.detailed_merge_status.clone()),
            })
        })
        .collect();

    Ok(GitLabStackStatusReport {
        project: project.to_owned(),
        url,
        rows,
    })
}

fn is_same_project(request: &GitLabMergeRequest) -> bool {
    request.source_project_id == Some(request.target_project_id)
}

fn merge_request_link(project_url: &str, iid: u64) -> String {
    format!("{project_url}/-/merge_requests/{iid}")
}

fn pull_request_record(project_url: &str, request: &GitLabMergeRequest) -> PullRequestRecord {
    PullRequestRecord {
        number: request.iid,
        title: request.title.clone(),
        body: request.description.clone(),
        head_branch: request.source_branch.clone(),
        base_branch: request.target_branch.clone(),
        html_url: Some(merge_request_link(project_url, request.iid)),
        draft: request.draft,
        merged: request.state == "merged",
        reviewers: ReviewerSelection::default(),
    }
}

fn lifecycle(status: Option<&GitLabMergeRequestStatus>) -> &'static str {
    let Some(request) = status.map(|status| &status.merge_request) else {
        return "unknown";
    };
    match request.state.as_str() {
        "opened" if request.draft => "draft",
        "opened" => "open",
        "merged" => "merged",
        "closed" => "closed",
        "locked" => "locked",
        _ => "unknown",
    }
}

#[cfg(test)]
#[path = "tests/gitlab_stack_status.rs"]
mod tests;
