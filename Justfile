set shell := ["bash", "-eu", "-o", "pipefail", "-c"]

lint *paths:
    cargo fmt --all
    cargo clippy --all-targets --all-features -- -D warnings

build *paths:
    cargo build --all-targets

[script]
install:
    cargo build --release --locked

    dest_root="${CARGO_INSTALL_ROOT:-${CARGO_HOME:-$HOME/.cargo}}"
    dest_dir="$dest_root/bin"
    dest="$dest_dir/jx"
    mkdir -p "$dest_dir"

    built="${CARGO_TARGET_DIR:-target}/release/jx"

    if [[ -f "$dest" ]] && cmp -s "$built" "$dest"; then
        echo "jx is already up to date at $dest"
    else
        install -m 755 "$built" "$dest"
        echo "Installed jx to $dest"
    fi

# Run all tests, or select suites by repository-relative test/source paths.
[script]
[positional-arguments]
test *paths:
    PYTHONDONTWRITEBYTECODE=1 python3 scripts/run-tests.py "$@"
