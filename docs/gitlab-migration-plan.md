# GitLab support: phased implementation plan

Ship four workflows first: clone a GitLab project, sync local changes with trunk, publish them as a stack of merge requests, and list incoming reviews. Keep GitHub behavior working throughout. Add shared API operations when a workflow needs them, not one interface per command. Git and Jujutsu still handle clone, fetch, rebase, and push.

## 0. Routing groundwork

- [x] Route current and global `remote-status` through a hosted repository identity and a narrow read interface. GitHub is still the only backend.
- [x] Reuse clients by hosting instance and credential source; reject unsupported API hosts before reading a token.
- [ ] Confirm the target GitLab instance and the credentials it allows. Validate writes on an operator-approved project before rolling out live use.

## 1. Clone

- [x] Resolve explicit GitLab clone URLs and named sources such as `work:platform/backend/api`. Preserve the full namespace in identity, checkout paths, and repo selectors.
- [x] Support the company host through configuration rather than inferring the provider from the hostname. Keep clone usable without a hosting API token.
- [x] Test nested namespaces, SSH and HTTPS URLs, and unchanged GitHub layout behavior.

## 2. Sync local work

- [x] Let a configured GitLab checkout use the existing fetch and rebase path without requiring GitHub context. This phase handles a single repository and never pushes.
- [x] Verify that sync updates trunk, preserves pending edits, and rebases unpublished changes without consulting the hosting API. Surface rebase conflicts with a nonzero exit status.
- [x] Require an explicit override rather than silently dropping a configured CI-gated rebase policy.

## 3. Publish and resync a stack

- [x] Use typed GitLab SDK endpoints for project and MR operations, with a transport that sends tokens only to the configured HTTPS instance and does not follow redirects.
- [x] Reuse the local stack planner and bookmark push. Publish parent-first: the root targets trunk, and a child targets its parent branch. Publish each linear path separately when a stack branches. Leave cross-project publishing for later.
- [x] Store the instance, project, local MR number, and pushed branch separately from GitHub metadata. Reuse those identities on repeat publish and sync.
- [x] Verify MR identities and targets before pushing rebased branches. Stop on conflicts, remote branch drift, or an unverified MR. Leave merged or closed MR cleanup for later.

## 4. List incoming reviews

- [ ] For one selected instance and viewer, list open PRs or MRs assigned to them or requesting their review. Deduplicate by project and local request number.
- [ ] Show title, author, draft state, and the link returned by the provider. Keep GitHub's existing review behavior.
- [ ] Represent deferred GitLab signals as **unknown** or **not supported**. Log the provider, capability, and reason once per refresh rather than once per row; never log credentials or API payloads. Distinguish unsupported signals from API failures and empty results.

## MVP acceptance

- [ ] On the target GitLab instance: clone a nested project, sync after trunk advances, publish a two-change stack, and republish without duplicate MRs.
- [ ] Advance trunk again and sync the published stack. Verify the rebased branches, unchanged MR numbers, and correct parent targets.
- [ ] Confirm that an MR assigned to the viewer or requesting their review appears in `jx review`, and that the same MR appears only once if it matches both.
- [ ] Run the existing GitHub regression suite and confirm the same commands still work on a GitHub checkout.

## After the MVP

- [ ] Use the missing-capability logs and real workflows to prioritize GitLab CI, approvals, discussions, merge readiness, and remote/trunk status. Never turn an unknown signal into a passing one.
- [ ] Add broader review discovery and offline review support when needed. Scope persistent caches and local actions to the instance, project, and viewer as appropriate before enabling shared cached workflows.
- [ ] Revisit cross-project publishing, project bootstrap, `sync --all`, and CI-gated rebase policies once single-repository sync is reliable.
