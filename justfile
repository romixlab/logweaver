# `just jobs=N <recipe>` caps build and test parallelism for that run; unset leaves CARGO_BUILD_JOBS and
# NEXTEST_TEST_THREADS as inherited, or at cargo's default (the CPU count)
jobs := ""
export CARGO_BUILD_JOBS := if jobs != "" { jobs } else { env_var_or_default('CARGO_BUILD_JOBS', num_cpus()) }
export NEXTEST_TEST_THREADS := if jobs != "" { jobs } else { env_var_or_default('NEXTEST_TEST_THREADS', 'num-cpus') }
# Cargo's own warnings (an unused workspace dependency, a manifest key) are errors, as in CI
export CARGO_BUILD_WARNINGS := env_var_or_default('CARGO_BUILD_WARNINGS', 'deny')

default:
    @just --list

# The tests. `just test`: all of them (test-all). `just test --changed`: only the crates changed against main and
# the crates that depend on them (through changedtests when installed, otherwise the full suite)
test *flags:
    {{ if flags == "--changed" { "changedtests run" } else { just_executable() + " test-all " + flags } }}

# Every test: nextest, the doctests and the builds of `just check`
test-all: check
    cargo nextest run --workspace --no-fail-fast --no-tests=warn
    # nextest does not run doctests
    cargo test --workspace --doc -q

# cargo check what tests don't build: the contract without std, for the browser and for a bare-metal target
check:
    RUSTFLAGS="-D warnings" cargo check -p logweaver_core -p logweaver_redact -p logweaver_marks --target wasm32-unknown-unknown
    RUSTFLAGS="-D warnings" cargo check -p logweaver_core -p logweaver_redact --target thumbv7em-none-eabihf

# Checks only, never edits: formatting, typos, clippy, rustdoc and every lint of spirit_level.toml
lint:
    cargo fmt --all --check
    typos
    cargo clippy --workspace --all-targets -- -D warnings
    cargo clippy --workspace --all-targets --all-features -- -D warnings
    RUSTDOCFLAGS="-D warnings" cargo doc --workspace --no-deps --all-features
    spl check --progress never

# A release step: saves the API snapshot of each crate with one (logweaver_core, logweaver_answer, logweaver_remote_api) at the new
# version into its api_snapshots/, committed with the release
release-files:
    WW_API_SAVE=1 cargo nextest run -p logweaver_core -p logweaver_answer -p logweaver_remote_api --no-tests=fail evolution

# Formats the Rust code and the TOML files
fmt:
    cargo fmt --all
    taplo fmt

# Puts the logweaver command on PATH
install:
    cargo build --profile deploy --locked -p logweaver_cli
    if command -v binkeep >/dev/null; then binkeep list put logweaver "$PWD/deploy/binkeep.toml" && binkeep install logweaver "$PWD/target/deploy"; else cargo install --path crates/logweaver_cli --profile deploy --locked; fi

# Bring this checkout up to main: refuses on local changes, then pull, build, test
deploy:
    test -z "$(git status --porcelain)" || { git status --short; echo "local changes, refusing to deploy"; exit 1; }
    git pull --ff-only
    just install
    just test
