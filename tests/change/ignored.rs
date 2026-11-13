//! Ignored state is edited locally through the same apply contract.

use super::*;

#[test]
fn ignored_edits_bypass_revision_guards_without_snapshotting_or_rewriting_history() {
    for colocated in [false, true] {
        let repo = TestRepo::with_colocation(colocated);
        let target = repo.new_change("@");
        fs::write(repo.root.join(".gitignore"), "state/\n").unwrap();
        fs::create_dir(repo.root.join("state")).unwrap();
        fs::write(repo.root.join("state/session.json"), "before\n").unwrap();
        fs::write(repo.root.join("file.txt"), "unsnapshotted work\n").unwrap();
        let current = repo.current_commit();
        let output = repo.apply_at(
            &repo.root,
            "not-a-revision",
            "not-a-commit-hash",
            json!([{ "op": "edit", "path": "state/session.json", "edits": [{ "old_text": "before", "new_text": "after" }] }]),
        );
        assert!(output.status.success(), "{output:?}");
        assert_eq!(
            json_output(output),
            json!({ "changed": true, "working_files": ["state/session.json"] })
        );
        assert_eq!(
            fs::read_to_string(repo.root.join("state/session.json")).unwrap(),
            "after\n"
        );
        assert_eq!(
            fs::read_to_string(repo.root.join("file.txt")).unwrap(),
            "unsnapshotted work\n"
        );
        assert_eq!(repo.current_commit(), current);
        assert_eq!(
            repo.read(&target, "file.txt")["snapshot"],
            target["snapshot"]
        );
        assert!(!repo
            .jj(&[
                "--ignore-working-copy",
                "file",
                "list",
                "-r",
                change_id(&target)
            ])
            .contains("state/"));
    }
}

#[test]
fn ignored_batches_support_ordered_operations_and_final_state_noops() {
    let repo = TestRepo::new();
    fs::write(repo.root.join(".gitignore"), "state/\n").unwrap();
    let target = repo.new_change("@");
    let applied = repo.apply(
        &target,
        json!([
            { "op": "write", "path": "state/new", "content": "alpha beta gamma\n" },
            { "op": "edit", "path": "state/new", "edits": [
                { "old_text": "alpha", "new_text": "longer prefix" },
                { "old_text": "gamma", "new_text": "g" }
            ] },
            { "op": "move", "from": "state/new", "to": "state/nested/moved" },
            { "op": "write", "path": "state/temporary", "content": "temporary" },
            { "op": "delete", "path": "state/temporary" }
        ]),
    );
    assert_eq!(applied["changed"], true);
    assert!(applied.get("snapshot").is_none());
    assert_eq!(
        fs::read_to_string(repo.root.join("state/nested/moved")).unwrap(),
        "longer prefix beta g\n"
    );
    assert!(!repo.root.join("state/new").exists());
    assert!(!repo.root.join("state/temporary").exists());
    let noop = repo.apply(
        &target,
        json!([
            { "op": "write", "path": "state/nested/moved", "content": "longer prefix beta g\n" },
            { "op": "write", "path": "state/temporary", "content": "temporary" },
            { "op": "delete", "path": "state/temporary" }
        ]),
    );
    assert_eq!(noop["changed"], false);
    let deleted = repo.apply(
        &target,
        json!([{ "op": "delete", "path": "state/nested/moved" }]),
    );
    assert_eq!(deleted["changed"], true);
    assert!(!repo.root.join("state/nested/moved").exists());
}

#[test]
fn invalid_ignored_batches_leave_all_files_unchanged() {
    let repo = TestRepo::new();
    fs::write(repo.root.join(".gitignore"), "state/\n").unwrap();
    fs::create_dir(repo.root.join("state")).unwrap();
    fs::write(repo.root.join("state/file"), "before before\n").unwrap();
    fs::write(repo.root.join("state/binary"), [0xff]).unwrap();
    let target = repo.new_change("@");
    for failing in [
        json!({ "op": "edit", "path": "state/file", "edits": [{ "old_text": "before", "new_text": "ambiguous" }] }),
        json!({ "op": "edit", "path": "state/file", "edits": [{ "old_text": "missing", "new_text": "missing" }] }),
        json!({ "op": "edit", "path": "state/binary", "edits": [{ "old_text": "x", "new_text": "y" }] }),
        json!({ "op": "move", "from": "state/file", "to": "state/binary" }),
        json!({ "op": "delete", "path": "state/missing" }),
        json!({ "op": "write", "path": "state/new/child", "content": "parent is a file" }),
    ] {
        let output = repo.apply_output(
            &target,
            json!([
                { "op": "write", "path": "state/new", "content": "must not write" },
                failing
            ]),
        );
        assert!(!output.status.success());
        assert_eq!(json_output(output)["error"]["code"], "invalid_request");
        assert!(!repo.root.join("state/new").exists());
        assert_eq!(
            fs::read_to_string(repo.root.join("state/file")).unwrap(),
            "before before\n"
        );
        assert_eq!(fs::read(repo.root.join("state/binary")).unwrap(), [0xff]);
    }
}

#[test]
fn mixed_batches_and_moves_are_rejected_before_changing_disk_or_history() {
    let repo = TestRepo::new();
    fs::write(repo.root.join(".gitignore"), "state/\n").unwrap();
    fs::create_dir(repo.root.join("state")).unwrap();
    fs::write(repo.root.join("state/file"), "local\n").unwrap();
    let target = repo.new_change("@");
    for operations in [
        json!([
            { "op": "write", "path": "state/file", "content": "must not write" },
            { "op": "write", "path": "file.txt", "content": "must not commit" }
        ]),
        json!([
            { "op": "write", "path": "file.txt", "content": "must not commit" },
            { "op": "write", "path": "state/file", "content": "must not write" }
        ]),
        json!([{ "op": "move", "from": "file.txt", "to": "state/moved" }]),
        json!([{ "op": "move", "from": "state/file", "to": "moved.txt" }]),
    ] {
        let output = repo.apply_output(&target, operations);
        assert!(!output.status.success());
        let result = json_output(output);
        assert_eq!(result["error"]["code"], "invalid_request");
        assert!(result["error"]["message"]
            .as_str()
            .unwrap()
            .contains("separate batches"));
        assert_eq!(
            fs::read_to_string(repo.root.join("state/file")).unwrap(),
            "local\n"
        );
        assert_eq!(
            repo.read(&target, "file.txt")["snapshot"],
            target["snapshot"]
        );
        assert!(!repo.root.join("moved.txt").exists());
    }
}

#[test]
fn nested_rules_negations_and_excluded_directories_follow_workspace_ignore_rules() {
    let repo = TestRepo::new();
    fs::write(repo.root.join(".gitignore"), "*.tmp\n!keep.tmp\ncache/\n").unwrap();
    fs::create_dir(repo.root.join("nested")).unwrap();
    fs::write(repo.root.join("nested/.gitignore"), "!keep.tmp\n*.local\n").unwrap();
    fs::create_dir(repo.root.join("cache")).unwrap();
    fs::write(repo.root.join("cache/.gitignore"), "!keep.tmp\n").unwrap();
    let mut target = repo.new_change("@");
    for path in [
        "state.tmp",
        "nested/state.tmp",
        "nested/state.local",
        "cache/keep.tmp",
    ] {
        let output = repo.apply_at(
            &repo.root.join("nested"),
            "unused",
            "unused",
            json!([{ "op": "write", "path": path, "content": "local" }]),
        );
        assert!(output.status.success(), "{output:?}");
        assert_eq!(json_output(output)["working_files"], json!([path]));
        assert_eq!(fs::read_to_string(repo.root.join(path)).unwrap(), "local");
    }
    for path in ["keep.tmp", "nested/keep.tmp", "state.local"] {
        target = repo.apply(
            &target,
            json!([{ "op": "write", "path": path, "content": "recorded" }]),
        );
        assert_eq!(repo.read(&target, path)["content"], "recorded");
        assert!(!repo.root.join(path).exists());
    }
}

#[test]
fn global_excludes_and_repository_excludes_route_to_working_files() {
    for colocated in [false, true] {
        let repo = TestRepo::with_colocation(colocated);
        let global = repo.directory.path().join("config/git/ignore");
        fs::create_dir_all(global.parent().unwrap()).unwrap();
        fs::write(global, "*.global\n").unwrap();
        let git = repo.root.join(if colocated {
            ".git"
        } else {
            ".jj/repo/store/git"
        });
        fs::create_dir_all(git.join("info")).unwrap();
        fs::write(git.join("info/exclude"), "*.repo\n").unwrap();
        fs::write(repo.root.join(".gitignore"), "!keep.global\n!keep.repo\n").unwrap();
        let mut target = repo.new_change("@");
        for path in ["state.global", "state.repo"] {
            let output = repo.apply_at(
                &repo.root,
                "unused",
                "unused",
                json!([{ "op": "write", "path": path, "content": "local" }]),
            );
            assert!(output.status.success(), "{output:?}");
            assert_eq!(json_output(output)["working_files"], json!([path]));
            assert_eq!(fs::read_to_string(repo.root.join(path)).unwrap(), "local");
        }
        for path in ["keep.global", "keep.repo"] {
            target = repo.apply(
                &target,
                json!([{ "op": "write", "path": path, "content": "recorded" }]),
            );
            assert_eq!(repo.read(&target, path)["content"], "recorded");
            assert!(!repo.root.join(path).exists());
        }
    }
}

#[test]
fn configured_global_excludes_override_the_default_ignore_file() {
    let repo = TestRepo::new();
    fs::write(
        repo.directory.path().join(".gitconfig"),
        "[core]\nexcludesFile = ~/custom-ignore\n",
    )
    .unwrap();
    fs::write(repo.directory.path().join("custom-ignore"), "*.custom\n").unwrap();
    let output = repo.apply_at(
        &repo.root,
        "unused",
        "unused",
        json!([{ "op": "write", "path": "state.custom", "content": "local" }]),
    );
    assert!(output.status.success(), "{output:?}");
    assert_eq!(
        json_output(output)["working_files"],
        json!(["state.custom"])
    );
    assert_eq!(
        fs::read_to_string(repo.root.join("state.custom")).unwrap(),
        "local"
    );
}

#[cfg(unix)]
#[test]
fn ignored_file_edits_refuse_symlinks_and_preserve_modes_on_moves() {
    use std::os::unix::fs::{symlink, PermissionsExt as _};
    let repo = TestRepo::new();
    fs::write(repo.root.join(".gitignore"), "state/\n").unwrap();
    fs::create_dir(repo.root.join("state")).unwrap();
    let outside = repo.directory.path().join("outside");
    fs::create_dir(&outside).unwrap();
    fs::write(outside.join("file"), "outside").unwrap();
    symlink(&outside, repo.root.join("state/link")).unwrap();
    symlink(outside.join("file"), repo.root.join("state/file-link")).unwrap();
    let target = repo.new_change("@");
    for path in ["state/link/file", "state/file-link", "state"] {
        let output = repo.apply_output(
            &target,
            json!([{ "op": "write", "path": path, "content": "must not write" }]),
        );
        assert!(!output.status.success());
        assert_eq!(json_output(output)["error"]["code"], "invalid_request");
        assert_eq!(fs::read_to_string(outside.join("file")).unwrap(), "outside");
    }
    fs::write(repo.root.join("state/executable"), "before").unwrap();
    fs::set_permissions(
        repo.root.join("state/executable"),
        fs::Permissions::from_mode(0o751),
    )
    .unwrap();
    let applied = repo.apply(&target, json!([
        { "op": "edit", "path": "state/executable", "edits": [{ "old_text": "before", "new_text": "after" }] },
        { "op": "move", "from": "state/executable", "to": "state/moved" }
    ]));
    assert_eq!(applied["changed"], true);
    assert_eq!(
        fs::read_to_string(repo.root.join("state/moved")).unwrap(),
        "after"
    );
    assert_eq!(
        fs::metadata(repo.root.join("state/moved"))
            .unwrap()
            .permissions()
            .mode()
            & 0o777,
        0o751
    );
    assert!(!repo.root.join("state/executable").exists());
}
