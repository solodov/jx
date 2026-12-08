use super::*;

/// Publishes a selected stack using the same JJ revision selection as GitHub.
pub(in crate::commands) fn publish(
    context: &LocalRepositoryContext,
    origin: &str,
    request: &StackPublishRequest,
    environment: &RuntimeEnvironment,
    services: &dyn CommandServices,
    progress: &dyn ProgressSink,
) -> Result<CommandResult, CommandError> {
    if request.task_id.is_some()
        || !request.labels.is_empty()
        || !request.reviewers.is_empty()
        || !request.fixes.is_empty()
        || request.fixes_attached
        || !request.ready.is_empty()
        || !request.draft.is_empty()
    {
        return Err(failed("GitLab stack publish does not yet support task, label, reviewer, fix, or readiness options"));
    }
    let GitLabOrigin { repository, source } = resolve_origin(context, origin)?;
    let slug = repository.slug();
    if context.config.repo.sync_for_slug(&slug).push_access() == Some(false) {
        return Err(failed("Repository policy disallows pushing to origin"));
    }
    let api = GitLabClient::for_source(source, environment).map_err(api_failure)?;
    publish_with_client(
        context,
        origin,
        request,
        services,
        progress,
        &repository,
        &api,
    )
}

pub(super) fn publish_with_client(
    context: &LocalRepositoryContext,
    origin: &str,
    request: &StackPublishRequest,
    services: &dyn CommandServices,
    progress: &dyn ProgressSink,
    repository: &ForgeRepository,
    api: &GitLabClient,
) -> Result<CommandResult, CommandError> {
    let file = GitLabStackFile::open(&context.repository_root, true)?.expect("requested creation");
    let saved = file.read()?;
    if let Some(state) = &saved {
        check_repository(state, repository)?;
    }
    progress.status("Planning GitLab merge requests…");
    services.working_copy_snapshot(&context.workspace_root)?;
    let mut jj = JjWorkspace::load(&context.workspace_root)?;
    jj.check_stack_origin(origin)?;
    let selection = stack_publish_selection(&request.revisions, request.apply_to_stack);
    let facts = non_empty_stack_publish_facts(
        jj.stack_publish_facts(&selection, StackBasePolicy::CurrentTrunk)?,
    )?;
    let project = api.project_id(repository).map_err(api_failure)?;
    let mut state = saved.unwrap_or_else(|| GitLabStackState {
        host: repository.instance.host.clone(),
        project: repository.slug(),
        project_id: project,
        branches: BTreeMap::new(),
    });
    if project != state.project_id {
        return Err(failed(
            "GitLab project ID changed; refusing to publish over the saved stack",
        ));
    }
    let viewer = api.viewer_id().map_err(api_failure)?;
    let plan = plan_publish(&facts, &jj, api, &state, viewer)?;
    progress.finish();
    if !request.yes {
        for entry in &plan {
            eprintln!("{} → {}", entry.branch, entry.target);
        }
        if !confirm_publish_prompt(
            &format!(
                "Publish {} GitLab merge request(s) to {}?",
                plan.len(),
                repository.slug()
            ),
            false,
        )? {
            return Ok(CommandResult::success("cancelled\n".to_owned()));
        }
    }

    let changed_files = facts
        .publish_indexes
        .iter()
        .flat_map(|index| facts.nodes[*index].workspace.changed_files.iter().cloned())
        .collect::<BTreeSet<_>>()
        .into_iter()
        .collect::<Vec<_>>();
    run_selected_repo_checks(
        &context.workspace_root,
        services,
        RepoCheckTrigger::PullRequest,
        context.config.repo.checks_for_slug(
            &state.project,
            RepoCheckTrigger::PullRequest,
            &changed_files,
        ),
    )?;
    let bookmarks = plan
        .iter()
        .map(|entry| (entry.branch.clone(), entry.commit.clone()))
        .collect::<Vec<_>>();
    jj.ensure_bookmarks(&bookmarks)?;
    let branches = plan
        .iter()
        .map(|entry| StackBranchPush {
            branch: entry.branch.clone(),
            commit: entry.commit.clone(),
            change: entry.change.clone(),
            previous: state
                .branches
                .get(&entry.branch)
                .map(|saved| saved.pushed_commit.clone()),
            base_branch: entry.target.clone(),
            base_commit: entry.base_commit.clone(),
        })
        .collect::<Vec<_>>();
    progress.status("Pushing GitLab stack branches…");
    jj.push_checked_stack(origin, &branches)?;
    progress.status("Publishing GitLab merge requests…");
    let mut stdout = String::new();
    for entry in plan {
        let mr = match entry.existing {
            Some(existing) if existing.target_branch != entry.target => api
                .retarget(project, existing.iid, &entry.target)
                .map_err(api_failure)?,
            Some(existing) => existing,
            None => api
                .create(
                    project,
                    &entry.branch,
                    &entry.target,
                    &entry.title,
                    &entry.description,
                )
                .map_err(api_failure)?,
        };
        validate_request(
            &mr,
            project,
            &entry.branch,
            state.branches.get(&entry.branch).map(|saved| saved.iid),
        )?;
        require_target(&mr, &entry.target)?;
        state.branches.insert(
            entry.branch.clone(),
            PublishedGitLabBranch {
                change_id: entry.change,
                pushed_commit: entry.commit,
                target_branch: entry.target.clone(),
                iid: mr.iid,
            },
        );
        file.write(&state)?;
        stdout.push_str(&format!(
            "{} → {}  {}/-/merge_requests/{}\n",
            entry.branch,
            entry.target,
            repository.https_url(),
            mr.iid
        ));
    }
    progress.finish();
    Ok(CommandResult::success(stdout))
}

struct PublishEntry {
    branch: String,
    commit: String,
    change: String,
    target: String,
    base_commit: String,
    title: String,
    description: String,
    existing: Option<MergeRequest>,
}

/// Establishes every target and existing MR before pushing any branch.
fn plan_publish(
    facts: &StackPublishFacts,
    jj: &JjWorkspace,
    api: &GitLabClient,
    state: &GitLabStackState,
    viewer: u64,
) -> Result<Vec<PublishEntry>, CommandError> {
    let selected = facts
        .publish_indexes
        .iter()
        .copied()
        .collect::<BTreeSet<_>>();
    let last = *selected.last().expect("nonempty selection");
    let mut target = facts.nodes[0].workspace.origin_branch.clone();
    let mut base_commit = origin_commit(jj, &target)?;
    let mut plan = Vec::new();
    for (index, node) in facts.nodes.iter().enumerate().take(last + 1) {
        let change = &node.workspace.target_change;
        if change.is_empty || node.workspace.changed_files.is_empty() {
            continue;
        }
        let branch = format!("jx/{}", change.change_id);
        let saved = state.branches.get(&branch);
        if let Some(saved) = saved {
            if saved.change_id != change.change_id {
                return Err(failed(format!(
                    "Saved GitLab branch `{branch}` points to a different change"
                )));
            }
        }
        if !selected.contains(&index)
            && (saved.is_none()
                || jj.origin_bookmark_commit_id(&branch)?.as_deref() != Some(&change.commit_id))
        {
            return Err(failed(format!("Parent `{branch}` is not published at its current change; include it with `--apply-to-stack` or `--revision`")));
        }
        let existing = match saved {
            Some(saved) => Some(api.get(state.project_id, saved.iid).map_err(api_failure)?),
            None => api
                .find_open(state.project_id, &branch)
                .map_err(api_failure)?,
        };
        if let Some(mr) = &existing {
            validate_request(mr, state.project_id, &branch, saved.map(|saved| saved.iid))?;
            if mr.author.id != viewer {
                return Err(failed(format!(
                    "GitLab MR !{} for `{branch}` belongs to another author",
                    mr.iid
                )));
            }
            if mr.target_branch != target {
                // Only a selected, previously managed MR can be retargeted; never undo a manual edit.
                let can_retarget = selected.contains(&index)
                    && saved.is_some_and(|saved| mr.target_branch == saved.target_branch);
                if !can_retarget {
                    require_target(mr, &target)?;
                }
            }
        }
        if selected.contains(&index) {
            let (title, description) = change
                .description
                .split_once('\n')
                .unwrap_or((&change.description, ""));
            if title.trim().is_empty() {
                return Err(failed(format!(
                    "Describe change `{}` before publishing",
                    change.change_id
                )));
            }
            plan.push(PublishEntry {
                branch: branch.clone(),
                commit: change.commit_id.clone(),
                change: change.change_id.clone(),
                target,
                base_commit,
                title: title.trim().to_owned(),
                description: description.trim().to_owned(),
                existing,
            });
        }
        target = branch;
        base_commit = change.commit_id.clone();
    }
    Ok(plan)
}
