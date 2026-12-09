use super::*;
use crate::{
    github::SurveyPullRequest,
    gitlab::{collect_survey_pages, GitLabSurveyRequest, API_HOST},
};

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
            let perf = PerfLog::from_environment(services.environment);
            gitlab(api, &project, &perf)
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
        author_display_name: None,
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

async fn gitlab(
    api: &GitLabClient,
    project: &str,
    perf: &PerfLog,
) -> Result<StackSurveyReport, GitLabError> {
    let url = format!("https://{API_HOST}/{project}");
    let requests = collect_survey_pages(async |page, cursor| {
        // Emit each page independently so completed work survives a killed survey.
        let mut span = perf.start(
            "gitlab.stack_survey.page",
            [perf_attr("repo", project), perf_attr("page", page)],
        );
        let result = api.survey_page(project, cursor).await;
        match &result {
            Ok(page) => span.set([perf_attr("mr_count", page.request_count())]),
            Err(error) => span.record_error(error),
        }
        span.end();
        result
    })
    .await?;
    let rows = requests
        .into_iter()
        .map(|request| gitlab_row(request, project, &url))
        .collect();
    Ok(StackSurveyReport {
        provider: "gitlab",
        repository: project.to_owned(),
        url,
        rows: domain::order_survey_rows(rows),
    })
}

fn gitlab_row(request: GitLabSurveyRequest, project: &str, repository_url: &str) -> StackSurveyRow {
    let (author, author_display_name) = request
        .author
        .map(|user| (Some(user.username), user.name))
        .unwrap_or_default();
    StackSurveyRow {
        number: request.iid,
        title: request.title,
        author,
        author_display_name,
        branch: request.source_branch,
        target_branch: request.target_branch,
        url: format!("{repository_url}/-/merge_requests/{}", request.iid),
        same_repository: request
            .source_project
            .is_some_and(|source| source.full_path == project),
        draft: request.draft,
        check_status: request
            .head_pipeline
            .map(|pipeline| pipeline.status.to_ascii_lowercase()),
        review_status: request.approved.map(|approved| {
            match (approved, request.approvals_required) {
                (true, Some(0)) => "not needed",
                (true, _) => "approved",
                (false, _) => "pending",
            }
            .to_owned()
        }),
        merge_status: request
            .detailed_merge_status
            .map(|status| status.to_ascii_lowercase()),
        parent: None,
        depth: 0,
    }
}
