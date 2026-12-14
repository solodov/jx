use super::*;
use crate::gitlab::{
    collect_open_request_pages, collect_open_requests, GitLabOpenRequest,
    OpenRequestDetailCoverage, API_HOST,
};

/// Loads live status for one checkout. Personal GitHub keeps its existing cache pipeline.
pub(super) async fn load_checkout(
    services: &ProductionServices<'_>,
    origin: &StackStatusOrigin,
    scope: StackStatusScope,
    metadata: Option<&StackMetadata>,
) -> Result<Option<StackStatusReport>, String> {
    match origin {
        StackStatusOrigin::GitHub(context) if scope == StackStatusScope::Everyone => {
            github(services, context).await.map(Some)
        }
        StackStatusOrigin::GitHub(_) => Ok(None),
        StackStatusOrigin::GitLab { repository, policy } => {
            let project = gitlab_status_project(repository)?;
            let api = services
                .gitlab_client()
                .map_err(|error| error.to_string())?;
            let perf = PerfLog::from_environment(services.environment);
            let report = match scope {
                StackStatusScope::Mine => domain::gitlab_stack_status(
                    &project,
                    metadata.expect("personal status supplies local stack metadata"),
                    api,
                )
                .await
                .map(StackStatusReport::from),
                StackStatusScope::Everyone => {
                    let overlap =
                        services.environment.variable("JX_GITLAB_OVERLAP_REQUESTS") != Some("0");
                    gitlab(api, &project, &perf, overlap).await
                }
            };
            report
                .map(|report| Some(report.with_display_policy(policy)))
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
    overlap: bool,
) -> Result<StackStatusReport, GitLabError> {
    let url = format!("https://{API_HOST}/{project}");
    let requests = if overlap {
        gitlab_overlapped_requests(api, project, perf).await?
    } else {
        collect_open_request_pages(async |page, cursor| {
            perf.measure_request(
                "gitlab.stack_survey.page",
                [perf_attr("repo", project), perf_attr("page", page)],
                api.open_request_page(project, cursor),
                |page| vec![perf_attr("mr_count", page.request_count())],
            )
            .await
        })
        .await?
    };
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

/// Fetches IDs and status concurrently, logging each request for comparison with serial timings.
async fn gitlab_overlapped_requests(
    api: &GitLabClient,
    project: &str,
    perf: &PerfLog,
) -> Result<Vec<GitLabOpenRequest>, GitLabError> {
    collect_open_requests(
        async |page, cursor| {
            perf.measure_request(
                "gitlab.stack_survey.list_page",
                [perf_attr("repo", project), perf_attr("page", page)],
                api.open_request_ids(project, cursor),
                |page| vec![perf_attr("mr_count", page.request_count())],
            )
            .await
        },
        async |page, ids| {
            perf.measure_request(
                "gitlab.stack_survey.detail_batch",
                [
                    perf_attr("repo", project),
                    perf_attr("page", page),
                    perf_attr("chunk_size", ids.len()),
                ],
                api.open_request_details(project, ids, OpenRequestDetailCoverage::Exact),
                |requests| vec![perf_attr("mr_count", requests.len())],
            )
            .await
        },
    )
    .await
}
