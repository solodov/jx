# Review management

`jx review` combines the review inboxes for the hosts you have credentials for,
regardless of the current checkout. GitHub keeps its existing assignment and
review visibility rules. GitLab.com shows merge requests awaiting your review,
not ordinary assignments.

## Visibility and local state

Dismissal changes the local inbox, not the review on the host. A request can
come back when it needs attention again. GitLab dismissals belong to the
reviewer and the target project, not the checkout. Approval-based dismissal
and review history are GitHub-only.

The GitHub store keeps snapshots, history, and visibility actions. GitLab
keeps its inbox cache separate and reads only the last snapshot for the current
credential. A failed refresh is reported rather than treated as an empty
inbox.

Use `jx review --help` and its subcommand help for filtering, dismissal, and
history. Press `?` in the dashboard for effective keybindings. Repository policy
and manual actions are configured through the usual
[configuration layers](configuration.md).

## Source

- [Inbox and dismissal behavior](../src/commands/review.rs)
- [Pull-request storage](../src/repository/pull_request_store.rs)
- [Repository review policy](../src/repository/config/repo_policy.rs)
