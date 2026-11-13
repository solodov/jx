"""Run all tests, or select Rust suites and Python tests by repository path."""

import argparse
import subprocess
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
NEXTEST = [
    "cargo", "nextest", "run", "--status-level", "fail", "--final-status-level", "fail"
]


def main(argv=None):
    """Validate every requested path before running the selected test commands."""
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("paths", nargs="*", help="Repository-relative test or source paths")
    args = parser.parse_args(argv)
    try:
        commands = test_commands(args.paths)
    except ValueError as error:
        parser.error(str(error))
    for command in commands:
        result = subprocess.run(command, cwd=ROOT, check=False)
        if result.returncode:
            return result.returncode
    return 0


def test_commands(paths):
    """Map paths to their owning test suites without silently running unrelated suites."""
    if not paths:
        return [NEXTEST + ["--all-targets"], python_discovery("scripts")]

    commands = []
    for value in paths:
        path = (ROOT / value).resolve()
        if not path.exists():
            raise ValueError(f"test path does not exist: {value}")
        try:
            relative = path.relative_to(ROOT)
        except ValueError:
            raise ValueError(f"test path is outside the repository: {value}") from None
        parts = relative.parts
        if not parts:
            for command in test_commands([]):
                if command not in commands:
                    commands.append(command)
            continue
        if parts[0] in ("src", "tests") and path.is_file() and path.suffix != ".rs":
            raise ValueError(f"not a Rust source path: {value}")
        if parts[0] == "tests":
            if len(parts) == 1:
                targets = sorted((ROOT / "tests").glob("*.rs"))
                if not targets:
                    raise ValueError(f"no Rust integration suites found: {value}")
                command = NEXTEST + [
                    argument for target in targets for argument in ("--test", target.stem)
                ]
            else:
                # Nested modules belong to the adjacent top-level integration binary.
                target = Path(parts[1]).stem if len(parts) == 2 and path.is_file() else parts[1]
                if not (ROOT / "tests" / f"{target}.rs").is_file():
                    raise ValueError(f"no Rust integration suite owns: {value}")
                command = NEXTEST + ["--test", target]
        elif parts[0] == "src":
            command = NEXTEST + ["--lib"]
            if len(parts) > 1 and parts[1] not in ("lib.rs", "main.rs"):
                module = Path(parts[1]).stem
                command += ["-E", f"test(/^{module}::/)"]
        elif parts[0] == "scripts":
            if path.is_dir():
                command = python_discovery(str(relative))
            else:
                test_path = path if path.name.endswith("_test.py") else path.with_name(
                    path.stem.replace("-", "_") + "_test.py"
                )
                if not test_path.is_file():
                    raise ValueError(f"no Python test file owns: {value}")
                command = ["python3", "-m", "unittest", str(test_path.relative_to(ROOT))]
        else:
            raise ValueError(f"unsupported test path: {value}; use src/, tests/, or scripts/")
        if command not in commands:
            commands.append(command)
    return commands


def python_discovery(directory):
    """Build the standard unittest discovery command for a script directory."""
    return ["python3", "-m", "unittest", "discover", "-s", directory, "-p", "*_test.py"]


if __name__ == "__main__":
    sys.exit(main())
