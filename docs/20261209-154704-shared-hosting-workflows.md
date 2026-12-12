---
id: 20261209-154704-shared-hosting-workflows
title: Shared GitHub and GitLab workflows for jx 0.5
status: completed
created: 2026-12-09
updated: 2026-12-09
currentPhase: 6
externalRef:
origin:
---

# Shared GitHub and GitLab workflows for jx 0.5

## Outcome

Resolve a repository once, share local Git and pull-request decisions, and keep API calls specific to each provider. GitHub and GitLab should behave the same where the commands do the same work. Where a capability differs, report that explicitly rather than falling through to a GitHub path.

Each checkbox is a separately reviewable change. Extract or move code without changing behavior when that makes the next fix smaller. Keep existing public crate paths when moving shared types. Don’t introduce a provider trait that covers every command; add a narrow interface only when a shared workflow has two implementations that need it.

## 1. Resolve repository identity once

- [x] **Share explicit remote parsing.** Separate the hosted repository (provider, host, full namespace/project path) and Git remote URL from the layout source name. Make clone, workspace discovery, and existing-origin dispatch agree. Fix the confirmed case where an explicit nested `gitlab.com` URL is rejected without a configured GitLab source. Keep `owner/repo` GitHub shorthand, layout-rule precedence, ambiguous-source errors, and managed workspace destinations stable.
- [x] **Adopt the result incrementally.** Move workspace policy and hooks to the real repository slug, then migrate sync and stack dispatch one caller at a time. Centralize branch and pull-request links. Keep `owner/path` config rules and checkout roots separate from the host-qualified remote identity.
- [x] **Separate API support from Git transport.** Select API clients and credentials from the resolved provider only when a command needs them. Keep GitHub’s token and cache behavior separate from `JX_GITLAB_TOKEN`. Keep GitLab.com API support explicit and allow configured self-managed origins to use supported Git-only paths without sending the GitLab.com token to them.

Starting points: [layout resolution](../src/repository/config/layout.rs), [repository context](../src/repository/context.rs), [workspace identity](../src/commands/work.rs), [auth](../src/repository/auth.rs). Test SSH and HTTPS URLs, nested projects with and without a configured source, managed workspaces, and host/token isolation.

## 2. Make local Git commands and sync provider-neutral

- [x] **Decouple `stack plan`.** Make local stack facts load from the workspace and revision selection without a GitHub context or API token.
- [x] **Decouple `fetch`.** Reuse the origin and jj fetch path already used by current-repo sync. Bring `fetch -a` over separately so GitLab checkouts aren’t silently skipped and the existing safe-to-fetch check still applies.
- [x] **Share current-repo sync reporting.** Keep fetch, rebase, optional trunk advancement, and tracked push in the common Git step. Report request updates and metadata failures separately from Git results, including partial success. Keep provider-specific rebase guards and metadata updates behind that step. GitLab metadata sync should still update existing requests only and preserve readiness and reviewers.
- [x] **Add guarded GitLab support to `sync -a`.** Establish how to determine push access and divergence without a GitHub client before enabling writes. Preserve fetch-only and skip behavior when access or safe mutation can’t be established. GitLab bulk sync defaults to fetch-only and requires an explicit push-access rule. It defers pushes if the working copy is unsafe or fetch discovers changed remote refs. Mixed-provider tests cover both cases and preserve GitHub behavior.

Starting points: [fetch and sync orchestration](../src/commands/handlers.rs), [GitLab sync](../src/commands/gitlab_sync.rs), [sync rendering](../src/commands/render/sync.rs).

## 3. Use the same per-checkout status loader

- [x] **Consolidate loading, not rendering.** Route current, global, and dashboard status through the same per-checkout loader. Repository selection stays outside it, as does rendering. Audience decides which facts to load. Keep the shared rows, ordering, configured actions, last-good-dashboard behavior, and v1 JSON fields. Keep `--everyone` read-only, including `.jx/stack.toml`.
- [x] **Benchmark personal GitLab detail batching.** After the loader split, try fetching details for the authored and saved request IDs in batches instead of loading each request and its approvals serially. Don’t fetch the all-author listing to get personal status. Compare rows and saved closed/merged reminders as well as API count and latency. Keep the current loader if batching can’t preserve the data or doesn’t improve refresh time. The ExaCare comparison covered an open, closed, and merged request. The detail batch needed one call instead of four, with a 1.09s median versus 1.64s for REST and no differences in the checked fields. Personal batches fall back to REST if incomplete.
- [x] **Supply verified GitLab head commits to dashboard actions.** Carry the head SHA when the API supplies it and resolve it in the selected checkout. If the SHA can’t be verified locally, leave revision-dependent actions unavailable. Test overlapping request numbers, multiple clones, and forks with matching branch names.

Starting points: [current and global status](../src/commands/stack.rs), [all-author loader](../src/commands/services/open_stack_requests.rs), [personal GitLab loader](../src/domain/gitlab_stack_status.rs), [JSON output](../src/commands/stack_status/json.rs), [action resolution](../src/commands/pr_actions.rs).

## 4. Share publishing at the seams that already match

- [x] **Share the post-confirmation Git step.** Turn approved plans into bookmarks and pushes in one place. Return push results per branch. Preserve cancellation before mutation, parent-first ordering, and the distinction between a push and a metadata-only publish.
- [x] **Share the publish plan.** Make one plan carry the commit, branches, title, body, readiness, and reviewer intent that feed the existing picker and preview. Keep GitLab reviewer ID lookup and draft-title encoding in the GitLab adapter. Keep GitHub event handlers and generated stack descriptions on the GitHub side. Preserve explicit reviewers on drafts, GitLab’s per-request save on partial failure, and retry without duplicate requests.

Starting points: [GitHub publish](../src/commands/stack.rs), [GitLab publish](../src/commands/stack/gitlab_publish.rs), [shared confirmation](../src/commands/stack/publish_confirmation.rs). No new label, fixes, or team-reviewer support is implied by sharing the plan.

## 5. Bind durable stack state to the right repository

- [x] **Reuse the dashboard’s host-qualified request key.** Move shared request identity and records out of provider-specific modules as callers adopt them. Keep checkout identity separate for navigation and local actions. Make the repository association in `.jx/stack.toml` explicit before expanding cached selectors. Read legacy files, but don’t silently bind ambiguous entries to a new origin. Test old files, changed origins, and request numbers reused on different hosts.
- [x] **Use verified stack state in more commands.** Bring local `stack show` and `stack open` to GitLab, then add cached request-number selectors for `stack publish` and readiness flags. Keep this separate from any change to live refresh or move/sync behavior. Leave the GitHub review inbox and its SQLite schema alone until GitLab review-inbox support has its own requirements.

Starting points: [navigation keys](../src/commands/dashboard/navigation.rs), [durable stack metadata](../src/repository/workspace_metadata.rs), [publish selectors](../src/commands/stack/selectors.rs), [review store](../src/repository/pull_request_store.rs).

## 6. Release 0.5.0

- [x] **Bump the package version in a release-only change.** Set `jx` to `0.5.0` in [`Cargo.toml`](../Cargo.toml) and update its entry in [`Cargo.lock`](../Cargo.lock) without changing dependencies. Give operators a way to verify the installed version if the CLI still lacks `--version`.
- [x] **Run the release checks.** Build, lint, and tests passed using [the development guide](development.md). The 0.5.0 binary cloned, located, and fetched GitHub and nested GitLab.com fixture checkouts from local remotes. Controlled responses covered mixed-provider status and draft publish previews. No live pull requests were written. See the [0.5.0 release notes](releases/0.5.0.md) for supported workflows and limits.

Start with explicit remote parsing. Once the shared origin is in place, the local Git, status, and publish work can advance independently. The release bump comes last; don’t fold it into a prep refactor.
