#!/usr/bin/env python3
"""Summarize jx JSONL perf logs around command executions."""

from __future__ import annotations

import argparse
import json
import re
from collections import defaultdict
from datetime import datetime, timedelta
from pathlib import Path
from typing import Any

DEFAULT_LOG_PATH = Path.home() / ".local" / "state" / "jx" / "jx-perf.log"


def main() -> int:
    args = parse_args()
    records, skipped = read_records(args.path.expanduser())
    if not records:
        print(f"no perf records found in {args.path}")
        return 1

    print(f"log: {args.path.expanduser()}")
    print(
        f"records: {len(records)}  lines: {records[-1]['_lineno']}  "
        f"skipped: {skipped}"
    )

    if args.tail:
        print(f"\nlast {args.tail} records:")
        for record in records[-args.tail :]:
            print_event(record)

    commands = matching_commands(records, args.command)
    if not commands:
        if args.command:
            print(f"\nno command.run records matched {args.command!r}")
        else:
            print("\nno command.run records found")
        return 1

    print("\nlatest matching command.run records:")
    for command in commands[-args.latest :]:
        print_command(command)
        for step in command.get("steps", []):
            print_step(step, indent="  ")

    for command in commands[-args.latest :]:
        print_window(records, command, args.top_steps)

    return 0


def parse_args() -> argparse.Namespace:
    parser = argparse.ArgumentParser(
        description="Summarize jx JSONL perf logs around command.run spans."
    )
    parser.add_argument(
        "path",
        nargs="?",
        type=Path,
        default=DEFAULT_LOG_PATH,
        help=f"perf log path, including numbered archives (default: {DEFAULT_LOG_PATH})",
    )
    parser.add_argument(
        "--command",
        help=(
            "command filter. Matches command, command_path, or command_path prefix "
            "such as sync, stack, or stack.publish"
        ),
    )
    parser.add_argument(
        "--latest",
        type=positive_int,
        default=1,
        help="number of latest matching command windows to analyze (default: 1)",
    )
    parser.add_argument(
        "--tail",
        type=positive_int,
        default=0,
        help="also print the last N raw perf records",
    )
    parser.add_argument(
        "--top-steps",
        type=positive_int,
        default=30,
        help="maximum slow timing steps per span; diagnostics are always shown (default: 30)",
    )
    return parser.parse_args()


def positive_int(value: str) -> int:
    parsed = int(value)
    if parsed < 0:
        raise argparse.ArgumentTypeError("value must be non-negative")
    return parsed


def read_records(path: Path) -> tuple[list[dict[str, Any]], int]:
    """Read retained JSONL history oldest first, preserving physical source locations."""
    records: list[dict[str, Any]] = []
    skipped = 0
    lineno = 0
    for source in log_paths(path):
        with source.open(encoding="utf-8") as handle:
            for file_lineno, line in enumerate(handle, 1):
                lineno += 1
                line = line.strip()
                if not line:
                    continue
                try:
                    record = json.loads(line)
                except json.JSONDecodeError:
                    skipped += 1
                    continue
                if not isinstance(record, dict):
                    skipped += 1
                    continue
                record["_lineno"] = lineno
                record["_source"] = str(source)
                record["_file_lineno"] = file_lineno
                if started_at := record.get("started_at"):
                    start = datetime.fromisoformat(started_at.replace("Z", "+00:00"))
                    record["_start"] = start
                    record["_end"] = start + timedelta(
                        microseconds=record.get("duration_us", 0)
                    )
                records.append(record)
    return records, skipped


def log_paths(path: Path) -> list[Path]:
    """Find numbered archives without matching lock files or other logs."""
    pattern = re.compile(re.escape(path.name) + r"\.([1-9][0-9]*)")
    archives = []
    for candidate in path.parent.iterdir():
        if match := pattern.fullmatch(candidate.name):
            archives.append((int(match[1]), candidate))
    sources = [source for _, source in sorted(archives, reverse=True)]
    if path.exists() or not sources:
        sources.append(path)
    return sources


def matching_commands(
    records: list[dict[str, Any]], command_filter: str | None
) -> list[dict[str, Any]]:
    commands = [record for record in records if record.get("op") == "command.run"]
    if not command_filter:
        return commands
    return [record for record in commands if command_matches(record, command_filter)]


def command_matches(record: dict[str, Any], command_filter: str) -> bool:
    command = str(record.get("command", ""))
    command_path = str(record.get("command_path", ""))
    return (
        command == command_filter
        or command_path == command_filter
        or command_path.startswith(f"{command_filter}.")
    )


def print_window(
    records: list[dict[str, Any]], command: dict[str, Any], top_steps: int
) -> None:
    start = command.get("_start")
    end = command.get("_end")
    if not start or not end:
        return

    nested = [
        record
        for record in records
        if record is not command
        and record.get("_start")
        and start <= record["_start"] <= end
        and (
            command.get("pid") is None
            or record.get("pid") is None
            or record["pid"] == command["pid"]
        )
    ]
    print(
        f"\n=== window for command {record_location(command)} "
        f"{command.get('started_at', '')} {duration(command)} ==="
    )
    print_command(command)
    print(f"nested records: {len(nested)}")
    print_sync_diagnostics(nested)
    print_aggregate(nested)
    print_step_spans(nested, top_steps)


def print_sync_diagnostics(records: list[dict[str, Any]]) -> None:
    """Show sync decisions and PR observations independently of timing rankings."""
    rows = []
    for record in records:
        op = record.get("op", "")
        if (
            op == "jj.fetch_origin"
            or op == "github.update_pull_request"
            or (op.startswith("github.") and "merged" in record)
        ):
            rows.append((record["_start"], record["_lineno"], -1, op, record))
        for index, step in enumerate(record.get("steps", [])):
            if not step.get("diagnostic"):
                continue
            recorded_at = step.get("recorded_at")
            timestamp = (
                datetime.fromisoformat(recorded_at.replace("Z", "+00:00"))
                if recorded_at
                else record["_start"]
            )
            detail = {"repo": record.get("repo", ""), **step}
            rows.append((timestamp, record["_lineno"], index, step["name"], detail))
    if not rows:
        return
    print("sync diagnostics (execution order):")
    for timestamp, _, _, label, detail in sorted(rows, key=lambda row: row[:3]):
        extras = join_attrs(detail, ["repo", "workspace_root", *SYNC_DIAGNOSTIC_KEYS])
        print(f"  {timestamp.isoformat()} {label}: {extras}")


SYNC_DIAGNOSTIC_KEYS = [
    "rebase_strategy", "force_rebase", "protected_rebase_root_count",
    "protected_rebase_roots", "change", "change_id", "phase", "decision", "outcome",
    "original_commit", "old_commit", "old_parents", "new_commit", "new_parents",
    "replacement_parent", "updated_trunk", "bookmarks", "empty_policy",
    "conflict_before", "conflict_after", "new_conflict", "conflict_paths",
    "conflict_paths_truncated", "conflicted_parents", "diagnostic_error", "branch", "remote", "tracked",
    "deleted", "old_remote_target", "new_remote_target", "old_local_target",
    "new_local_target", "conflicted_commits", "number", "head_branch", "found",
    "cache_hit", "merged", "draft", "base_before_known", "base_before",
    "merged_before", "requested_base", "base", "update_title", "update_body",
    "update_base", "skipped_conflicted_count",
]


def print_aggregate(records: list[dict[str, Any]]) -> None:
    aggregate: dict[str, dict[str, int]] = defaultdict(
        lambda: {"count": 0, "total": 0, "max": 0, "errors": 0}
    )
    for record in records:
        stats = aggregate[str(record.get("op", ""))]
        stats["count"] += 1
        duration_us = int(record.get("duration_us", 0))
        stats["total"] += duration_us
        stats["max"] = max(stats["max"], duration_us)
        stats["errors"] += int(record.get("status") == "error")

    if not aggregate:
        return

    print("aggregate by op (overlapping totals):")
    for op, stats in sorted(
        aggregate.items(), key=lambda item: item[1]["total"], reverse=True
    ):
        print(
            f"  {op:<48} count={stats['count']:>3} "
            f"total={seconds(stats['total']):>9} max={seconds(stats['max']):>9} "
            f"errs={stats['errors']}"
        )


def print_step_spans(records: list[dict[str, Any]], top_steps: int) -> None:
    spans = sorted(
        [
            record for record in records
            if any(not step.get("diagnostic") for step in record.get("steps", []))
        ],
        key=lambda record: record.get("duration_us", 0),
        reverse=True,
    )
    if not spans:
        return

    print("spans with steps:")
    for span in spans:
        extras = event_extras(span)
        suffix = f"  {extras}" if extras else ""
        print(f"  span {record_location(span)} {event_label(span)} {duration(span)}{suffix}")
        for step in sorted(
            [step for step in span.get("steps", []) if not step.get("diagnostic")],
            key=lambda item: item.get("duration_us", 0), reverse=True
        )[:top_steps]:
            print_step(step, indent="    ")


def print_command(record: dict[str, Any]) -> None:
    print_event(record)


def print_event(record: dict[str, Any]) -> None:
    extras = event_extras(record)
    suffix = f"  {extras}" if extras else ""
    print(
        f"{record_location(record)} {record.get('started_at', ''):<28} "
        f"{event_label(record):<48} {str(record.get('status', '')):<5} "
        f"{duration(record):>9}{suffix}"
    )


def record_location(record: dict[str, Any]) -> str:
    """Show the archive filename and its own line number when available."""
    if source := record.get("_source"):
        return f"{Path(source).name}:{record['_file_lineno']}"
    return f"line {record['_lineno']}"


def print_step(step: dict[str, Any], indent: str) -> None:
    extras = step_extras(step)
    suffix = f"  {extras}" if extras else ""
    print(f"{indent}{step.get('name', ''):<60} {duration(step):>9}{suffix}")


def event_label(record: dict[str, Any]) -> str:
    return str(record.get("op") or "")


def event_extras(record: dict[str, Any]) -> str:
    keys = [
        "command_path",
        "command",
        "mode",
        "repo",
        "page",
        "mr_count",
        "current_dir",
        "workspace_root",
        "annotation_count",
        "immutable_commit_count",
        "scope",
        "workspace_root_count",
        "jj_workspace",
        "pid",
        "exit_code",
        "advance_trunk",
        "tracked_update_count",
        "pushable_update_count",
        "pushed_ref_count",
        "pushed_bookmark_count",
        "unchanged_bookmark_count",
        "pushed_commit_count",
        "bookmark_count",
        "chunk_count",
        "chunk_size",
        "unique_number_count",
        "retry_count",
        "completed_chunk_count",
        "status_count",
        "metadata_node_count",
        "synced_pr_count",
        "pull_request_count",
        "branch",
        "current_repaired",
        "changed_remote_bookmarks",
        "changed_remote_tags",
        "abandoned_commits",
        "rebased_trunk_children",
        "rebased_descendants",
        "skipped_trunk_children",
        "rebased_commit_count",
        "cache_hit",
        "number",
        "head_branch",
        "found",
    ]
    return join_attrs(record, [*keys, *SYNC_DIAGNOSTIC_KEYS])


def step_extras(step: dict[str, Any]) -> str:
    keys = [
        "output_bytes",
        "layout_root",
        "pattern_count",
        "directory_count",
        "read_dir_count",
        "entry_count",
        "workspace_root_count",
        "tracked_update_count",
        "pushable_update_count",
        "pushed_ref_count",
        "pushed_bookmark_count",
        "unchanged_bookmark_count",
        "pushed_commit_count",
        "bookmark_count",
        "bookmarks",
        "refresh_bookmark_count",
        "refresh_bookmarks",
        "chunk_index",
        "chunk_count",
        "attempt",
        "max_attempts",
        "number_count",
        "first_number",
        "last_number",
        "will_retry",
        "transient_error",
        "transient_error_kind",
        "status_count",
        "refspec_count",
        "fetch_tags",
        "child_count",
        "branch",
        "workspace_count",
        "import_abandoned_commit_count",
        "current_workspace_repaired",
        "repaired_workspace_count",
        "current_commit",
        "current_change",
        "previous_trunk",
        "trunk_commit",
        "updated_trunk",
        "current_before",
        "final_current",
        "workspace",
        "op_id",
        "op_id_before",
        "git_ref_path",
        "git_ref_exists",
        "git_ref_size",
        "git_ref_lock_exists",
        "git_ref_lock_size",
        "metadata_node_count",
        "pull_request_count",
        "changed_remote_bookmarks",
        "changed_remote_tags",
        "abandoned_commits",
        "rebased_trunk_children",
        "rebased_descendants",
        "skipped_trunk_children",
        "abandoned_empty_commits",
        "rebased_commit_count",
        "conflicted_rebased_commit_count",
        "repaired",
        "jj_total_us",
        "err",
    ]
    return join_attrs(step, [*keys, *SYNC_DIAGNOSTIC_KEYS])


def join_attrs(record: dict[str, Any], keys: list[str]) -> str:
    attrs = [
        f"{key}={record[key]}"
        for key in dict.fromkeys(keys)
        if key in record and key != "err"
    ]
    if err := record.get("err"):
        err = str(err).replace("\n", " ")
        attrs.append(f"err={err[:100]}")
    return ", ".join(attrs)


def duration(record: dict[str, Any]) -> str:
    return seconds(int(record.get("duration_us", 0)))


def seconds(duration_us: int) -> str:
    return f"{duration_us / 1_000_000:.3f}s"


if __name__ == "__main__":
    raise SystemExit(main())
