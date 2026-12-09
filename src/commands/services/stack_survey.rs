use super::*;
use crate::{github::SurveyPullRequest, gitlab::GitLabStackStatusApi};

/// Surveys open requests from every author without loading or maintaining local stack metadata.
pub(super) async fn load(
    services: &ProductionServices<'_>,
    local: LocalRepositoryContext,
) -> Result<StackSurveyReport, String> {
    match stack_status_origin_from_local(local).map_err(|error| error.to_string())? {
        StackStatusOrigin::GitHub(context) => github(services, &context).await,
        StackStatusOrigin::GitLab(identity) => {
            let project = gitlab_status_project(&identity)?;
            let api = services
                .gitlab_client()
                .map_err(|error| error.to_string())?;
            gitlab(api, &project)
                .await
                .map_err(|error| error.to_string())
        }
    }
}

async fn github(
    services: &ProductionServices<'_>,
    context: &RepositoryContext,
) -> Result<StackSurveyReport, String> {
    let github = services
        .traced_github_client(context)
        .map_err(|error| error.to_string())?;
    let repository = &context.origin.github;
    let requests = github_request(
        "list open pull requests for stack survey",
        github.inner.survey_open_pull_requests(repository),
    )
    .await
    .map_err(|error| error.to_string())?;
    let numbers = requests
        .iter()
        .map(|item| item.request.number)
        .collect::<Vec<_>>();
    let policy = context.config.repo.stack_status_for(repository);
    let statuses = github
        .pull_request_statuses(repository, &numbers)
        .await
        .map_err(|error| error.to_string())?
        .into_iter()
        .map(|status| {
            (
                status.number,
                domain::apply_pull_request_status_policy(status, &policy),
            )
        })
        .collect::<BTreeMap<_, _>>();
    let url = repository.https_url();
    let rows = requests
        .into_iter()
        .filter_map(|item| {
            let status = statuses.get(&item.request.number);
            if status.is_some_and(|status| status.closed || status.merged) {
                return None;
            }
            Some(github_row(item, status, &url))
        })
        .collect();
    Ok(StackSurveyReport {
        provider: "github",
        repository: repository.slug(),
        url,
        rows: domain::order_survey_rows(rows),
    })
}

fn github_row(
    item: SurveyPullRequest,
    status: Option<&PullRequestStatusRecord>,
    repository_url: &str,
) -> StackSurveyRow {
    let SurveyPullRequest {
        request,
        same_repository,
        author,
    } = item;
    StackSurveyRow {
        number: request.number,
        title: status
            .map(|status| status.title.clone())
            .unwrap_or(request.title),
        author: status.and_then(|status| status.author.clone()).or(author),
        branch: request.head_branch,
        target_branch: status
            .map(|status| status.base_branch.clone())
            .unwrap_or(request.base_branch),
        url: request
            .html_url
            .unwrap_or_else(|| format!("{repository_url}/pull/{}", request.number)),
        same_repository,
        draft: status.map_or(request.draft, |status| status.draft),
        check_status: status.map(|status| status.check_status.label().to_owned()),
        review_status: status.map(|status| status.review_status.label().to_owned()),
        merge_status: status.map(|status| status.merge_status.label().to_owned()),
        parent: None,
        depth: 0,
    }
}

async fn gitlab(api: &GitLabClient, project: &str) -> Result<StackSurveyReport, GitLabError> {
    let url = format!("https://{}/{project}", crate::gitlab::API_HOST);
    let mut rows = Vec::new();
    let mut seen = BTreeSet::new();
    for listed in api.survey_open_merge_requests(project).await? {
        if !seen.insert(listed.iid) {
            continue;
        }
        let status = api.merge_request_status(project, listed.iid).await?;
        let request = status
            .as_ref()
            .map_or(&listed, |status| &status.merge_request);
        if request.state != "opened" {
            continue;
        }
        let approvals = if status.is_some() {
            api.merge_request_approvals(project, request.iid).await?
        } else {
            None
        };
        rows.push(StackSurveyRow {
            number: request.iid,
            title: request.title.clone(),
            author: request
                .author
                .as_ref()
                .or(listed.author.as_ref())
                .map(|author| author.username.clone()),
            branch: request.source_branch.clone(),
            target_branch: request.target_branch.clone(),
            url: format!("{url}/-/merge_requests/{}", request.iid),
            same_repository: request.source_project_id == Some(request.target_project_id),
            draft: request.draft,
            check_status: status
                .as_ref()
                .and_then(|status| status.head_pipeline.as_ref())
                .map(|pipeline| pipeline.status.clone()),
            review_status: approvals.and_then(|approvals| match approvals.approved {
                Some(true) if approvals.approvals_required == Some(0) => {
                    Some("not needed".to_owned())
                }
                Some(true) => Some("approved".to_owned()),
                Some(false) => Some("pending".to_owned()),
                None => None,
            }),
            merge_status: status.and_then(|status| status.detailed_merge_status),
            parent: None,
            depth: 0,
        });
    }
    Ok(StackSurveyReport {
        provider: "gitlab",
        repository: project.to_owned(),
        url,
        rows: domain::order_survey_rows(rows),
    })
}
