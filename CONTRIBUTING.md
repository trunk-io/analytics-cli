# Contributing

These are instructions for building, running, and testing the Rust CLI locally. Note that any changes are tightly coupled with Trunk Flaky Test services.

## Prerequisites

- Install a nightly version of Cargo using [rustup](https://doc.rust-lang.org/cargo/getting-started/installation.html)
- Run `trunk tools install`

## Build

### Build Everything

```bash
cargo build
```

The CLI will be built to `target/debug/trunk-analytics-cli`

### Cross-Compiling for Other Linux Architectures

Release targets your machine cannot build natively (`powerpc64le-unknown-linux-gnu`, `s390x-unknown-linux-gnu`, `x86_64-unknown-illumos`) build in Docker with [cross](https://github.com/cross-rs/cross):

```bash
cargo install cross --git https://github.com/cross-rs/cross
cross build -p trunk-analytics-cli --profile=release --target=s390x-unknown-linux-gnu
```

Build only `-p trunk-analytics-cli`, as CI does; building the workspace links libraries the release binary must not need.

The ppc64le and s390x builds link glibc dynamically, and `Cross.toml` keeps them at glibc 2.28 or older so they run on RHEL 8 (zig for ppc64le, which the cross 0.2.5 release ignores; an old image for s390x). CI fails a build that needs a newer glibc. Use a fresh `CARGO_TARGET_DIR` when switching a target's image: build scripts compiled in one image may not run in another.

To try a binary, run it under the QEMU that ships in its cross image:

```bash
docker run --rm -v "$PWD:/repo" -w /repo ghcr.io/cross-rs/s390x-unknown-linux-gnu:0.2.5 \
  /linux-runner s390x target/s390x-unknown-linux-gnu/release/trunk-analytics-cli \
  validate --junit-paths cli/test_fixtures/junit0_fail.xml
```

s390x is big-endian, so it is the target most likely to show a byte-order bug.

### Package-Specific Build Instructions

For detailed build instructions for each supported package, see their respective README files:

- **Python Bindings**: See [context-py/README.md](context-py/README.md)
- **JavaScript/TypeScript Bindings**: See [context-js/README.md](context-js/README.md)
- **Ruby Gem (RSpec Plugin)**: See [rspec-trunk-flaky-tests/README.md](rspec-trunk-flaky-tests/README.md)

## Run

```bash
cargo build
./target/debug/trunk-analytics-cli upload --org-url-slug=trunk-io --token=${API_TOKEN} --test-collection-id=${TEST_COLLECTION_ID} --junit-paths=junit.xml
```

`API_TOKEN` is a v2 API key (`trunk_v2_...`) or a Trunk JWT, such as `trunk flakytests upload` passes; the CLI refuses an organization token before any call. See [Credentials](README.md#credentials).

You can generate sample junit files by running

```bash
cargo run --bin junit-mock .
```

You can change the API endpoint by setting `TRUNK_PUBLIC_API_ADDRESS=https://api.trunk.io`. The CLI calls only the Trunk API v2 routes under it (`/v2/test-collections/...`). To use localhost, use `TRUNK_PUBLIC_API_ADDRESS=http://localhost:9010`.

## Test

### Using nextest (Recommended)

This project uses [nextest](https://nexte.st/) for running Rust tests. It provides faster test execution, better output, and more reliable test runs.

Install nextest:

```bash
cargo install cargo-nextest --locked
```

Run tests with nextest:

```bash
# Run all tests
cargo nextest run

# Run tests with CI profile (includes JUnit output)
cargo nextest run --profile ci

# Run tests for a specific package
cargo nextest run -p <package-name>
```

### Using cargo test

You can also use the standard `cargo test` command if you really want:

```bash
cargo test
```

## Logging and Output

### Tracing Library

The `tracing` library is used for:

- **Sentry reporting**: Errors and warnings are automatically sent to Sentry for monitoring and debugging
- **Debug logging**: Internal debug information that helps with development and troubleshooting

**Important**: Tracing output does **not** surface to users unless they use the `--verbose` flag. By default, no tracing messages are shown in the console. They are primarily for Sentry reporting and debugging.

### Organization Slug Is Required for Telemetry

`--org-url-slug` (env `TRUNK_ORG_URL_SLUG`) is declared as a non-optional `String` on `UploadArgs`, which makes it a hard requirement for both `upload` and `test`. Keep it that way: the slug is what attributes a run to an organization across every kind of telemetry we collect.

- **Sentry**: `setup_logger` in `cli/src/main.rs` attaches it as an `org_url_slug` tag on every `tracing::error!()` event forwarded to Sentry, alongside `command_name` and `repo_root`. Those tags are how Trunk narrows Sentry to a single customer's CI runs when someone reports a failing upload — without the slug, an error report can't be tied back to an organization and we have to ask the user to reproduce.
- **Our own upload telemetry**: at the end of a run the CLI sends one OTLP metrics request (`api/src/otlp.rs`, `ApiClient::telemetry_upload_metrics`) to public-api's CLI telemetry metrics route, `/v2/telemetry/v1/metrics`, with the run's API key; a run with no key (a fork pull request) sends nothing. It holds an upload count and the upload and run duration histograms (delta, one data point each), with trunk1's telemetry-service labels and buckets, and each label value bounded the way trunk1's `boundedLabel` bounds it. The route stamps the org from the key rather than from the slug, and keeps only the metric and attribute names it lists for `trunk-analytics-cli` (trunk2 `ts/apps/public-api/src/products/telemetry`), so a new metric or attribute is dropped until it is added there too.

The slug also travels with the upload requests, builds the org-scoped links we print for uploads and tests (`api/src/urls.rs`), and backs the settings-page hint shown on unauthorized errors (`cli/src/error_report.rs`).

`validate` is the one exception. It runs entirely locally and does not accept the flag, so `Cli::org_url_slug()` returns the placeholder `"not used"` for that subcommand — errors from `validate` land in Sentry with that placeholder tag rather than a real org.

### The Outcome File Is a Contract with the `trunk` CLI

`trunk flakytests` runs this CLI as a child and reports how each run ended. The exit code can't tell failed tests from a failure of this CLI (`test` and `upload --test-process-exit-code` pass the test process's code through, and `cargo test` exits 101, like a panic here), so `trunk` sets `TRUNK_ANALYTICS_CLI_OUTCOME_FILE` and the run writes its cause there (`cli/src/outcome.rs`): `running` first, then one of the `Cause` names on every exit path, `crash` from the panic hook. `trunk` reports an analytics-cli `crash` (or a file left at `running`) as an error that pages Trunk's on-call, and every other cause as INFO or WARN. So:

- A new exit path must call `outcome::finish` (or go through `close_out_and_exit`); one that doesn't leaves `running` and reads as a crash.
- The cause names are matched by trunk2's `cli-core` (`analytics_cli::Cause`); a renamed or new name reads there as `unknown` until it is added on both sides.

### Superconsole

The `superconsole` library is used for **surfacing information to users**. This is the primary mechanism for displaying:

- Progress messages
- Status updates
- Final results
- User-facing error messages

### Error Handling

When errors occur:

1. **Always capture errors with `tracing::error!()`** - This ensures errors are logged to Sentry for monitoring
2. **Surface blocking errors to users via `superconsole`** - If an error blocks execution, it should be displayed to the user through the display system (see `cli/src/error_report.rs` for examples)

The pattern is:

- Use `tracing` for observability and debugging (Sentry + optional verbose output)
- Use `superconsole` for user-facing communication
- Errors that block execution should use both: `tracing` for logging and `superconsole` for user display

## Releasing

Releases are published in two places: GitHub releases, and `https://trunk.io/releases/analytics-cli/prod/` (the `trunk-releases` S3 bucket). Trunk's own consumers (the `analytics-uploader` action and the `trunk` CLI's `flakytests` command) read the S3 copy. GitHub releases stay, because the frozen legacy `trunk` launcher and customers' own scripts download from them.

1. **Cut**: run the `Release` workflow with the version. It builds, smoke-tests, creates a GitHub **prerelease**, and uploads the same assets to `releases/analytics-cli/prod/<version>/`. A version is immutable once published.
2. **Promote**: run the `Promote Release` workflow with the version. It points `channel-<major>.json` at it. With **`promote-latest`** ticked (off by default), and when the version is the newest release overall, it also points `channel.json` at it and marks it latest on GitHub. Leave it off to hold `channel.json` and GitHub's latest back: analytics-uploader v2.1.7 and older follow one of them, and many orgs pin those versions. The `trunk` CLI's `flakytests` (0.0.14 and later) reads `channel-1.json`, so it gets a 1.x release whether or not the box is ticked. Promoting a 0.x backport after 1.x moves only `channel-0.json` either way. A pointer never moves back unless you tick `allow-downgrade`, for a rollback. Do **not** mark a release latest in the GitHub UI, since that leaves the pointers behind.
3. **Backfill**: run `Mirror Releases to S3` to copy releases that predate the S3 lane (or that a failed run left incomplete). Pass space-separated tags or `all`. Re-running it is safe because complete versions are skipped. Each download is first checked against the sha256 digest GitHub recorded for it; releases from before June 2025 have no digest and are copied unchecked.

Layout under `releases/analytics-cli/prod/`:

- `channel.json`: `{"latest": "<version>"}`, the newest release overall. Read by the docs and by `trunk` CLI releases before 0.0.14.
- `channel-<major>.json`: the same shape, for the newest release of one major version (`channel-0.json`, `channel-1.json`). Each analytics-uploader major reads its own, so `@v2` stays on 0.x. The `trunk` CLI reads `channel-1.json`, so that pointer must never be removed or pointed at another major.
- Both are written with `Cache-Control: max-age=60` and are the only mutable objects.
- `<version>/<asset>`: each GitHub release asset under the same filename, e.g. `trunk-analytics-cli-x86_64-unknown-linux.tar.gz`.
- `<version>/manifest.json`: `{"version": "<version>", "artifacts": {"<asset>": {"sha256": "<hex>"}}}`, uploaded last, so its presence means the version is complete.

One-time prerequisite: the publishing workflows assume the IAM role `trunk-analytics-cli-release-role` in AWS account 443897627245 over GitHub OIDC, through the repository variable `TRUNK_RELEASES_PUBLISH_ROLE_ARN`. The role is granted only the `releases/analytics-cli/*` prefix, plus `s3:ListBucket` on it so a missing key reads as 404 rather than 403. Because this is a public repository, its trust should be restricted to `repo:trunk-io/analytics-cli:ref:refs/heads/main`, not `repo:trunk-io/analytics-cli:*`. See trunk2's `docs/runbooks/trunk-releases-publish-roles.md` for how these roles are created.
