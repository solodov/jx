use super::*;
use crate::gitlab::{collect_open_request_pages, API_HOST};

/// Loads every author's open requests without consulting or updating local stack metadata.
pub(super) async fn load(
    services: &ProductionServices<'_>,
    local: LocalRepositoryContext,
) -> Result<StackStatusReport, String> {
    match stack_status_origin_from_local(local).map_err(|error| error.to_string())? {
        StackStatusOrigin::GitHub(context) => github(services, &context).await,
        StackStatusOrigin::GitLab {
            identity,
            title_rewrites,
        } => {
            let project = gitlab_status_project(&identity)?;
            let api = services
                .gitlab_client()
                .map_err(|error| error.to_string())?;
            let perf = PerfLog::from_environment(services.environment);
            gitlab(api, &project, &perf)
                .await
                .map(|report| report.with_title_rewrites(&title_rewrites))
                .map_err(|error| error.to_string())
        }
    }
}

async fn github(
    services: &ProductionServices<'_>,
    context: &RepositoryContext,
) -> Result<StackStatusReport, String> {
    let github = services
        .traced_github_client(context)
        .map_err(|error| error.to_string())?;
    let repository = &context.origin.github;
    let mut requests = github_request(
        "list open pull requests",
        github.inner.list_open_pull_requests(repository),
    )
    .await
    .map_err(|error| error.to_string())?;
    requests.retain(|item| !item.request.draft);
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
        .map(|item| {
            let status = statuses.get(&item.request.number);
            StackStatusRow::github_open(
                item.request,
                status,
                item.author,
                item.same_repository,
                &url,
            )
        })
        .collect();
    let mut report =
        StackStatusReport::open_requests(RequestKind::Pull, repository.clone().into(), rows);
    report.wait_threshold_seconds = policy.review_wait_threshold_seconds;
    Ok(report)
}

async fn gitlab(
    api: &GitLabClient,
    project: &str,
    perf: &PerfLog,
) -> Result<StackStatusReport, GitLabError> {
    let url = format!("https://{API_HOST}/{project}");
    let requests = collect_open_request_pages(async |page, cursor| {
        // Keep the event name consumed by the perf analyzer, even when the command is interrupted.
        let mut span = perf.start(
            "gitlab.stack_survey.page",
            [perf_attr("repo", project), perf_attr("page", page)],
        );
        let result = api.open_request_page(project, cursor).await;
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
        .map(|request| StackStatusRow::gitlab_open(request, project, &url))
        .collect();
    Ok(StackStatusReport::open_requests(
        RequestKind::Merge,
        RequestRepository {
            host: API_HOST.to_owned(),
            slug: project.to_owned(),
        },
        rows,
    ))
}
