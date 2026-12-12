use super::*;
use crate::gitlab::{
    GitLabApprovals, GitLabError, GitLabMergeRequest, GitLabPersonalDetail, GitLabStackStatusApi,
    GitLabUser, API_HOST,
};
use crate::repository::gitlab_pull_request_url;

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
    #[serde(skip)]
    pub(crate) draft: bool,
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
                .is_none_or(|node_url| node_url == gitlab_pull_request_url(&url, iid))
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

    let statuses = personal_details(project, &ids, api).await?;
    records.retain(|record| !statuses.contains_key(&record.number));
    records.extend(statuses.values().map(|status| PullRequestRecord {
        number: status.iid,
        title: status.title.clone(),
        body: None,
        head_branch: status.branch.clone(),
        base_branch: status.target_branch.clone(),
        html_url: Some(gitlab_pull_request_url(&url, status.iid)),
        draft: status.draft,
        merged: status.state == "merged",
        reviewers: ReviewerSelection::default(),
    }));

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
            let status = statuses.get(&iid);
            Some(GitLabStackStatusRow {
                iid,
                title: row.node.title.clone(),
                branch: row.node.branch.clone(),
                target_branch: row.node.base_branch.clone(),
                url: gitlab_pull_request_url(&url, iid),
                depth: row.depth,
                lifecycle: lifecycle(status),
                draft: row.node.draft,
                pipeline_status: status.and_then(|status| status.pipeline_status.clone()),
                approvals: status.and_then(|status| status.approvals.clone()),
                reviewers: status
                    .map(|status| status.reviewers.clone())
                    .unwrap_or_default(),
                author: status.and_then(|status| status.author.clone()),
                parent_branch: row.node.parent_branch.clone(),
                head_oid: status.and_then(|status| status.sha.clone()),
                created_at: status.and_then(|status| status.created_at.clone()),
                merge_status: status.and_then(|status| status.merge_status.clone()),
            })
        })
        .collect();

    Ok(GitLabStackStatusReport {
        project: project.to_owned(),
        url,
        rows,
    })
}

/// Falls back when GraphQL can't provide a complete, comparable detail batch.
async fn personal_details(
    project: &str,
    ids: &BTreeMap<u64, String>,
    api: &dyn GitLabStackStatusApi,
) -> Result<BTreeMap<u64, GitLabPersonalDetail>, GitLabError> {
    if ids.is_empty() {
        return Ok(BTreeMap::new());
    }
    let iids = ids.keys().copied().collect::<Vec<_>>();
    if let Ok(Some(batch)) = api.personal_request_details(project, &iids).await {
        return Ok(batch
            .into_iter()
            .filter(|status| status.same_project && ids.get(&status.iid) == Some(&status.branch))
            .map(|status| (status.iid, status))
            .collect());
    }

    let mut statuses = BTreeMap::new();
    for (&iid, branch) in ids {
        let Some(status) = api
            .merge_request_status(project, iid)
            .await?
            .filter(|status| {
                let request = &status.merge_request;
                request.iid == iid && &request.source_branch == branch && is_same_project(request)
            })
        else {
            continue;
        };
        let request = status.merge_request;
        let state = match request.state.as_str() {
            "opened" => "opened",
            "merged" => "merged",
            "closed" => "closed",
            "locked" => "locked",
            _ => "unknown",
        };
        let approvals = if state == "opened" {
            api.merge_request_approvals(project, iid).await?
        } else {
            None
        };
        statuses.insert(
            iid,
            GitLabPersonalDetail {
                iid,
                state,
                draft: request.draft,
                same_project: true,
                title: request.title,
                branch: request.source_branch,
                target_branch: request.target_branch,
                pipeline_status: status.head_pipeline.map(|pipeline| pipeline.status),
                approvals,
                reviewers: status.reviewers,
                author: status.author,
                sha: status.sha,
                created_at: status.created_at,
                merge_status: status.detailed_merge_status,
            },
        );
    }
    Ok(statuses)
}

fn is_same_project(request: &GitLabMergeRequest) -> bool {
    request.source_project_id == Some(request.target_project_id)
}

fn pull_request_record(project_url: &str, request: &GitLabMergeRequest) -> PullRequestRecord {
    PullRequestRecord {
        number: request.iid,
        title: request.title.clone(),
        body: request.description.clone(),
        head_branch: request.source_branch.clone(),
        base_branch: request.target_branch.clone(),
        html_url: Some(gitlab_pull_request_url(project_url, request.iid)),
        draft: request.draft,
        merged: request.state == "merged",
        reviewers: ReviewerSelection::default(),
    }
}

fn lifecycle(status: Option<&GitLabPersonalDetail>) -> &'static str {
    let Some(request) = status else {
        return "unknown";
    };
    match request.state {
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
