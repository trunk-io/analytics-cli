# rspec-trunk-flaky-tests

RSpec plugin for Trunk Flaky Tests. This gem automatically uploads test results to detect and quarantine flaky tests. It integrates with RSpec to provide automatic flaky test detection, quarantining, and analytics. You can find the uploaded gem in [rubygems](https://rubygems.org/gems/rspec_trunk_flaky_tests).

## Overview

This gem provides an RSpec plugin that:

- Automatically uploads test results from your CI jobs
- Enables accurate flaky test detection
- Automatically quarantines flaky tests
- Provides analytics on test stability

The gem includes a native Rust extension (`rspec_trunk_flaky_tests`) that provides core parsing and validation functionality.

## Prerequisites

- Ruby 3.1 or later
- Bundler
- Rust and Cargo (for building the native extension)
- `rb-sys` gem (installed automatically via dependencies)

## Setup

### Installation

Install dependencies:

```bash
bundle install
```

## Building

### Build the Native Extension

Build the Rust extension:

```bash
bundle exec rake compile
```

This will compile the Rust code and generate the native extension in `lib/rspec_trunk_flaky_tests/`.

### Build for Release

Build the gem package:

```bash
bundle exec rake build
```

The gem will be built and available in `pkg/`.

### Cross-Platform Building

Build the native extension for a specific platform:

```bash
bundle exec rake native[x86_64-linux-gnu]
```

Supported platforms:

- `x86_64-linux-gnu`
- `x86_64-linux-musl` (Alpine and other musl-based distros)
- `aarch64-linux-gnu`
- `aarch64-linux-musl` (Alpine and other musl-based distros)
- `arm64-darwin`
- `x86_64-darwin`

## Testing

Run the test suite:

```bash
bundle exec rake test
```

This will:

1. Compile the native extension (if needed)
2. Run all RSpec tests in the `test/` directory

The default rake task runs the tests:

```bash
bundle exec rake
```

## Usage

### In Your RSpec Project

Add the gem to your `Gemfile`:

```ruby
gem 'rspec_trunk_flaky_tests'
```

Then require it in your `spec_helper.rb` or `rails_helper.rb`:

```ruby
require 'trunk_spec_helper'
```

### Environment Variables

For a complete list of environment variables that the gem accepts, see [`lib/trunk_spec_helper.rb`](lib/trunk_spec_helper.rb). The gem uses the same environment variables as the Trunk Analytics CLI for configuration overrides. `TRUNK_ORG_URL_SLUG` and a non-empty `TRUNK_API_TOKEN` activate the plugin; without either it stays off. Once active it needs `TRUNK_TEST_COLLECTION_ID` too, and `TRUNK_API_TOKEN` must be a v2 API key with the Upload test results permission. With no test collection, or with an organization token, loading the plugin raises `RSpec::Trunk::ConfigurationError`, so RSpec runs no examples and exits non-zero; set `DISABLE_RSPEC_TRUNK_FLAKY_TESTS=true` to run without Trunk. See [Credentials](../README.md#credentials).

#### `TRUNK_QUARANTINE_QUERY_FAILURE_EXIT`

When set to `true`, the RSpec run aborts on the first quarantine lookup failure. The current failing example is still marked as failed, but remaining examples are skipped and not executed. Partial test results are still uploaded via the normal `close` hook.

By default (when unset or not `true`), quarantine lookup failures print a warning and the run continues as normal.

```bash
TRUNK_QUARANTINE_QUERY_FAILURE_EXIT=true bundle exec rspec
```

#### `TRUNK_SUMMARY_OUTPUT_FILE`

When set to a file path, the gem writes a JSON summary of the run to that file after uploading: the test counts, and each failure with its Trunk test id and link. It's the same JSON that `trunk-analytics-cli upload --summary-output-file` writes, except that it has no `exitCode`, because RSpec decides the exit code. `trunk-analytics-cli summary-output-schema` prints its JSON Schema. Nothing is written when `TRUNK_LOCAL_UPLOAD_DIR` is set, since nothing is uploaded.

```bash
TRUNK_SUMMARY_OUTPUT_FILE=tmp/trunk-summary.json bundle exec rspec
```

#### `TRUNK_REPORT_SPEC_LOCATION`

When set to `true`, an example defined outside its spec file, such as a shared example or rswag's `run_test!`, is reported at the spec file RSpec reruns it from, and its code owners come from that file. The line is the `it_behaves_like` or `include_examples` call, or else the enclosing group in the spec. Other examples are unchanged.

The file is part of a test's id, so turning this on gives most of those examples new ids in Trunk, with no history, and quarantines set on their old ids no longer apply to them.

#### `TRUNK_LOCAL_UPLOAD_DIR` (Experimental)

> **⚠️ Experimental Feature**: This feature is experimental. Please reach out to support@trunk.io before attempting to use it.

When `TRUNK_LOCAL_UPLOAD_DIR` is set to a directory path, the RSpec gem will generate an `internal.bin` file and save it locally, relative to where the test was invoked. This disables the automatic upload to Trunk servers.

**Use case**: This is useful when uploads are failing directly within the context of RSpec, but you still want to use quarantining. By generating the `internal.bin` file locally, you can then upload it separately using the Trunk Analytics CLI.

**Usage**:

```bash
TRUNK_LOCAL_UPLOAD_DIR=./test-results bundle exec rspec
```

This will create an `internal.bin` file in the `./test-results` directory (relative to where the command was run).

**Uploading with the CLI**:

After generating the `internal.bin` file, you can upload it using the Trunk Analytics CLI. The CLI supports taking `internal.bin` files as input when running the upload command:

```bash
trunk upload --test-reports ./test-results/internal.bin --test-collection-id <TEST_COLLECTION_ID>
```

The CLI will automatically detect that the file is an `internal.bin` file (by its `.bin` extension) and process it accordingly, allowing you to still benefit from quarantining and other features.

## How Quarantining Works

Understanding the quarantining flow helps you know what to expect when using this gem. Here's a detailed walkthrough of what happens when you run your tests:

### Execution Flow

1. **Test Command Invocation**

   - When you run `bundle exec rspec`, the gem creates one test report that tracks all test results throughout the run.

2. **Test Execution with Lazy Quarantine Fetching**

   - Tests run one by one as normal.
   - When a test **fails**, the gem intercepts the failure through RSpec's `set_exception` hook.
   - **On the first failure**, the gem makes an API call to fetch the list of quarantined tests from Trunk servers. This list is then **cached in memory** for the remainder of the test run to minimize API calls. The list is also cached on disk with a TTL, configurable via the `TRUNK_QUARANTINED_TESTS_DISK_CACHE_TTL_SECS` environment variable (default 300s = 5m).
   - For each subsequent failure, the gem checks the cached quarantine list (no additional API calls).

3. **Quarantine Check and Exception Override**

   - When a test fails, the gem:
     - Generates a unique test identifier based on the test's location, name, classname, and file path. The path is relative to the working directory; a file outside it is given relative to the repository root (`TRUNK_REPO_ROOT`, or git's top level), or as an absolute path when it is outside the repository too. Earlier versions gave every file outside the working directory as an absolute path, so on upgrade the tests in such a file under the repository get new ids, with no history, and quarantines set on their old ids no longer apply.
     - Checks if this identifier exists in the cached quarantine list
     - If **quarantined**: Stores the exception in test metadata but returns `nil` instead of setting the exception. This makes RSpec treat the test as **passing**, even though it actually failed.
     - If **not quarantined**: Sets the exception normally, causing RSpec to mark the test as failed.

4. **Test Result Tracking**

   - After each test completes (whether it passed, failed, or was quarantined), the gem records the test result in the test report.
   - Quarantined tests are marked with `is_quarantined: true` in the report, preserving the original failure information for analytics purposes.

5. **Upload After All Tests Complete**

   - Once all tests have finished running, the gem finalizes the test report.
   - The gem serializes all test results (including quarantined tests) into an `internal.bin` file (protobuf format).
   - The `internal.bin` file is then uploaded to Trunk servers (unless `TRUNK_LOCAL_UPLOAD_DIR` is set).

6. **Exit Code Determination**
   - RSpec determines the exit code based on whether any **non-quarantined** tests failed.
   - If all failures were quarantined, RSpec exits with code `0` (success).
   - If any non-quarantined tests failed, RSpec exits with a non-zero code (failure).

### Example Scenario

Here's a concrete example of what happens during a test run:

```bash
1. Invoke: bundle exec rspec
2. Run test 1 → fails
   → API call: Fetch quarantined test list (first time, cached)
   → Check: Is test 1 quarantined? → Yes
   → Override exception: Test 1 marked as passing (but failure recorded)
3. Run test 2 → fails
   → Check cached quarantine list (no API call)
   → Check: Is test 2 quarantined? → Yes
   → Override exception: Test 2 marked as passing (but failure recorded)
4. Run test 3 → passes
   → No quarantine check needed
5. All tests complete
   → Upload: internal.bin with all test results (including quarantined failures)
6. Exit: Code 0 (all failures were quarantined)
```

### Important Notes

- **Lazy Loading**: The quarantine list is only fetched when the first test fails. If all tests pass, no API call is made.
- **Caching**: Once fetched, the quarantine list is cached for the entire test run to minimize API calls and improve performance.
- **Exception Override**: When a test is quarantined, the exception is stored in metadata but not set on the test, making RSpec treat it as passing. The original failure information is still preserved in the uploaded report.
- **Exit Code**: The exit code reflects whether any non-quarantined tests failed, allowing CI/CD pipelines to fail appropriately when real (non-quarantined) failures occur.
- **Test Reporting**: All test results, including quarantined failures, are uploaded to Trunk for analytics and tracking purposes.

## Project Structure

- `lib/` - Ruby library code
  - `rspec_trunk_flaky_tests.rb` - Main library entry point
  - `trunk_spec_helper.rb` - RSpec integration
  - `rspec_trunk_flaky_tests/` - Native extension binaries
- `ext/rspec_trunk_flaky_tests/` - Rust source code for the native extension
- `test/` - RSpec test files
- `spec/` - Test configuration
- `rspec_trunk_flaky_tests.gemspec` - Gem specification

## Development

### Building from Source

1. Clone the repository
2. Install dependencies: `bundle install`
3. Build the extension: `bundle exec rake compile`
4. Run tests: `bundle exec rake test`

### Debugging

The extension uses the `dev` profile by default when running tests. To use a different profile, set the `RB_SYS_CARGO_PROFILE` environment variable:

```bash
RB_SYS_CARGO_PROFILE=release bundle exec rake test
```

### Release

The gem is released using the GitHub Actions workflow at [`.github/workflows/release_ruby_gem.yml`](../.github/workflows/release_ruby_gem.yml).

To release a new version:

1. Trigger the workflow manually via GitHub Actions UI or API
2. Provide the release tag (version number) as input
3. The workflow will:
   - Build the gem for all supported platforms (`x86_64-linux-gnu`, `x86_64-linux-musl`, `aarch64-linux-gnu`, `aarch64-linux-musl`, `arm64-darwin`, `x86_64-darwin`)
   - Test the gem on all platforms with Ruby versions 3.1, 3.2, 3.3, 3.4, and 4.0
   - Publish the gem to RubyGems if all tests pass

The workflow automatically handles cross-compilation, testing, and publishing for all supported platforms.
