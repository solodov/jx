"""Regression coverage for path-scoped Justfile test selection."""

import contextlib
import importlib.util
import io
import subprocess
import tempfile
import unittest
from pathlib import Path
from unittest.mock import call, patch

SPEC = importlib.util.spec_from_file_location(
    "run_tests", Path(__file__).with_name("run-tests.py")
)
runner = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(runner)


class TestSelectionTest(unittest.TestCase):
    def setUp(self):
        directory = tempfile.TemporaryDirectory()
        self.addCleanup(directory.cleanup)
        self.root = Path(directory.name).resolve()
        for name in [
            "tests/change.rs", "tests/change/ignored.rs", "tests/config.rs",
            "src/lib.rs", "src/jj/change.rs", "src/commands/tests/change_help.rs",
            "scripts/run-tests.py", "scripts/run_tests_test.py", "Justfile",
        ]:
            path = self.root / name
            path.parent.mkdir(parents=True, exist_ok=True)
            path.touch()
        root = patch.object(runner, "ROOT", self.root)
        root.start()
        self.addCleanup(root.stop)

    def test_no_paths_preserve_the_full_rust_and_python_suites(self):
        self.assertEqual(runner.test_commands([]), [
            runner.NEXTEST + ["--all-targets"], runner.python_discovery("scripts")
        ])

    def test_integration_file_and_nested_module_select_only_the_owning_binary(self):
        for path in ["tests/change.rs", "tests/change/ignored.rs", "tests/change"]:
            self.assertEqual(runner.test_commands([path]), [
                runner.NEXTEST + ["--test", "change"]
            ])

    def test_duplicate_paths_do_not_repeat_suites(self):
        self.assertEqual(runner.test_commands([
            "./tests/change.rs", "tests/change/ignored.rs", "tests/config.rs"
        ]), [
            runner.NEXTEST + ["--test", "change"],
            runner.NEXTEST + ["--test", "config"],
        ])

    def test_source_paths_scope_unit_tests_to_the_owning_top_level_module(self):
        self.assertEqual(runner.test_commands(["src/jj/change.rs", "src/jj"]), [
            runner.NEXTEST + ["--lib", "-E", "test(/^jj::/)"]
        ])
        self.assertEqual(runner.test_commands(["src/commands/tests/change_help.rs"]), [
            runner.NEXTEST + ["--lib", "-E", "test(/^commands::/)"]
        ])

    def test_suite_directories_and_crate_root_select_complete_suites(self):
        self.assertEqual(runner.test_commands(["tests"]), [
            runner.NEXTEST + ["--test", "change", "--test", "config"]
        ])
        for path in ["src", "src/lib.rs"]:
            self.assertEqual(runner.test_commands([path]), [runner.NEXTEST + ["--lib"]])
        self.assertEqual(runner.test_commands(["."]), runner.test_commands([]))

    def test_python_file_or_source_selects_its_test_file_without_rust(self):
        expected = [["python3", "-m", "unittest", "scripts/run_tests_test.py"]]
        self.assertEqual(runner.test_commands(["scripts/run_tests_test.py"]), expected)
        self.assertEqual(runner.test_commands(["scripts/run-tests.py"]), expected)
        self.assertEqual(runner.test_commands(["scripts"]), [runner.python_discovery("scripts")])

    def test_absolute_paths_and_mixed_languages_work(self):
        self.assertEqual(runner.test_commands([
            str(self.root / "tests/change.rs"), "scripts/run_tests_test.py"
        ]), [
            runner.NEXTEST + ["--test", "change"],
            ["python3", "-m", "unittest", "scripts/run_tests_test.py"],
        ])

    def test_invalid_paths_are_rejected_instead_of_running_all_tests(self):
        for path in ["missing.rs", "Justfile", ".."]:
            with self.subTest(path=path), self.assertRaises(ValueError):
                runner.test_commands([path])

    def test_main_validates_every_path_before_starting_any_tests(self):
        with patch.object(runner.subprocess, "run") as run, contextlib.redirect_stderr(io.StringIO()):
            with self.assertRaises(SystemExit) as error:
                runner.main(["tests/change.rs", "missing.rs"])
            self.assertEqual(error.exception.code, 2)
            run.assert_not_called()
        with self.assertRaises(ValueError):
            runner.test_commands([".", "missing.rs"])

    def test_main_preserves_command_arguments_and_stops_on_failure(self):
        result = subprocess.CompletedProcess([], 17)
        with patch.object(runner.subprocess, "run", return_value=result) as run:
            self.assertEqual(runner.main(["tests/change.rs", "scripts/run_tests_test.py"]), 17)
            run.assert_called_once_with(
                runner.NEXTEST + ["--test", "change"], cwd=self.root, check=False
            )

    def test_main_runs_every_selected_suite_on_success(self):
        result = subprocess.CompletedProcess([], 0)
        paths = ["tests/change.rs", "scripts/run_tests_test.py"]
        with patch.object(runner.subprocess, "run", return_value=result) as run:
            self.assertEqual(runner.main(paths), 0)
            self.assertEqual(run.call_args_list, [
                call(command, cwd=self.root, check=False) for command in runner.test_commands(paths)
            ])


if __name__ == "__main__":
    unittest.main()
