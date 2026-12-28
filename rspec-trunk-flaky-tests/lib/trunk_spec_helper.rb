# frozen_string_literal: true

# Trunk RSpec Helper
#
# This helper integrates Trunk Flaky Tests with RSpec to automatically
# quarantine flaky tests and upload test results.
#
# Required environment variables:
#   TRUNK_ORG_URL_SLUG - Your organization's URL slug
#   TRUNK_API_TOKEN - A Trunk v2 API key (trunk_v2_...) with the Upload test results permission,
#     or a Trunk JWT that outlasts the run; the organization token is refused
#   TRUNK_TEST_COLLECTION_ID - The ID of the test collection to upload to
#
# Optional environment variables for repository metadata:
#   TRUNK_REPO_ROOT - Path to repository root
#   TRUNK_REPO_URL - Repository URL (e.g., https://github.com/org/repo.git)
#   TRUNK_REPO_HEAD_SHA - HEAD commit SHA
#   TRUNK_REPO_HEAD_BRANCH - HEAD branch name
#   TRUNK_REPO_HEAD_COMMIT_EPOCH - HEAD commit timestamp (seconds since epoch)
#   TRUNK_REPO_HEAD_AUTHOR_NAME - HEAD commit author name
#   TRUNK_PR_NUMBER - PR number, if uploading from a PR (normally inferred from CI environment variables)
#
# Optional environment variables for configuration:
#   TRUNK_CODEOWNERS_PATH - Path to a CODEOWNERS file, or to the directory that holds it
#   TRUNK_VARIANT - Variant name for test results (e.g., 'linux', 'pr-123')
#   TRUNK_DISABLE_QUARANTINING - Set to 'true' to disable quarantining
#   TRUNK_ALLOW_EMPTY_TEST_RESULTS - Set to 'true' to allow empty results
#   TRUNK_DRY_RUN - Set to 'true' to save bundle locally instead of uploading
#   TRUNK_USE_UNCLONED_REPO - Set to 'true' for uncloned repo mode
#   TRUNK_LOCAL_UPLOAD_DIR - Directory to save test results locally (disables upload)
#   TRUNK_SUMMARY_OUTPUT_FILE - Path to write a JSON summary of the uploaded results to
#   TRUNK_QUARANTINED_TESTS_DISK_CACHE_TTL_SECS - Time to cache quarantined tests on disk (in seconds)
#   TRUNK_QUARANTINE_QUERY_FAILURE_EXIT - Set to 'true' to abort the RSpec run when quarantine
#     lookup fails (remaining examples are skipped)
#   TRUNK_REPORT_SPEC_LOCATION - Set to 'true' to report an example defined outside its spec file
#     (a shared example, or one a library defines) at the spec file RSpec reruns it from
#   DISABLE_RSPEC_TRUNK_FLAKY_TESTS - Set to 'true' to completely disable Trunk
#
require 'rspec/core'
require 'rspec/core/formatters/exception_presenter'
require 'pathname'
require 'time'
require 'rspec_trunk_flaky_tests'

module RSpec
  # Trunk holds everything this gem defines (the native extension defines the
  # module and its classes: TestReport, Status, CIInfo, ...). Nothing is added to
  # the global namespace or to core classes; test/namespace_spec.rb enforces that.
  # trunk-ignore(rubocop/Metrics/ModuleLength)
  module Trunk
    ANSI_ESCAPE_PATTERN = %r{(?:\e[@-Z\\-_]|\e\[[0-?]*[ -/]*[@-~])}

    CORE_METHODS = {
      name: [Module.instance_method(:name), String],
      class: [Kernel.instance_method(:class), Module]
    }.freeze
    CLASS_SUPERCLASS = Class.instance_method(:superclass)
    KERNEL_IS_A = Kernel.instance_method(:is_a?)
    MODULE_TO_S = Module.instance_method(:to_s)
    MEMORY_ADDRESS = /:0x\h+>/

    # Raised when Trunk is configured to upload but can't: see .check_configuration!.
    class ConfigurationError < StandardError; end

    # Knapsack example detector instantiates all test cases in order to determine how to shard them
    # These instantiations should not generate test bundles, so we
    # disable the gem when running under knapsack_pro:rspec_test_example_detector
    KNAPSACK_DETECTOR_COMMANDS = %w[
      knapsack_pro:rspec_test_example_detector
      knapsack_pro:queue:rspec:initialize
    ].freeze

    # Example metadata keys this gem sets, each mapped to the unprefixed name it
    # used to be set under. The old names are deprecated: they are still written
    # (see .write_metadata) so existing readers keep working, but will be removed
    # in a future release.
    DEPRECATED_METADATA_KEYS = {
      trunk_quarantined_exception: :quarantined_exception,
      trunk_attempt_number: :attempt_number,
      trunk_is_description_generated: :is_description_generated
    }.freeze

    # trunk-ignore(rubocop/Metrics/ClassLength)
    class << self
      # The state for this RSpec process, or nil when Trunk is disabled.
      attr_reader :current_run

      def setup
        return if current_run || disabled?

        check_configuration!
        run = @current_run = Run.new
        RSpec::Core::Example.prepend(ExampleExtension)
        RSpec::Core::ExampleGroup.singleton_class.prepend(ExampleGroupExtension)
        RSpec.configure { |config| install(config, run) }
      end

      def install(config, run)
        # prepend_before, to also run ahead of before hooks configured before this file was required.
        config.prepend_before(:example) do |example|
          run.start_attempt(example)
          next unless run.abort_remaining?

          # RSpec starts no new examples once it wants to quit, so this is an in-place
          # re-run (e.g. rspec-retry), where a skip would hide the failure.
          failure = run.abort_failure(example)
          raise failure if failure

          skip('Quarantine lookup failed, skipping test run')
        end
        config.around(:each) { |example| Trunk.run_counting_attempts(example) }
        config.reporter.register_listener AnalyticsListener.new(run), :example_finished, :close
      end

      # An empty token counts as none: it is what a fork pull request's missing secret turns into.
      def disabled?
        knapsack_detector_mode? || ENV['DISABLE_RSPEC_TRUNK_FLAKY_TESTS'] == 'true' ||
          ENV['TRUNK_ORG_URL_SLUG'].nil? || ENV.fetch('TRUNK_API_TOKEN', '').strip.empty?
      end

      # A run with a token and a slug means to upload, so one that can't is an error rather than a
      # warning: a warning leaves the build green while uploads and quarantining stop, which is how
      # a dependency bot's upgrade to 1.0.0 would merge unnoticed. Raised while spec_helper loads,
      # so RSpec runs no examples and exits non-zero, as the CLI's `test` command does.
      def check_configuration!
        if ENV.fetch('TRUNK_TEST_COLLECTION_ID', '').strip.empty?
          configuration_error!('this run names no test collection. Set TRUNK_TEST_COLLECTION_ID to upload its ' \
                               "test results; the ID is on the collection's page in Trunk.")
        end
        refusal = RSpec::Trunk.token_refusal(ENV.fetch('TRUNK_API_TOKEN'))
        configuration_error!(refusal) if refusal
      end

      def configuration_error!(reason)
        raise ConfigurationError, "Trunk Flaky Tests: #{reason} To run without Trunk, set " \
                                  'DISABLE_RSPEC_TRUNK_FLAKY_TESTS=true.'
      end

      def knapsack_detector_mode?
        KNAPSACK_DETECTOR_COMMANDS.any? { |command| command_line.include?(command) }
      end

      def quarantine_query_failure_exit?
        ENV['TRUNK_QUARANTINE_QUERY_FAILURE_EXIT'] == 'true'
      end

      def disable_quarantining?
        ENV['TRUNK_DISABLE_QUARANTINING'] == 'true'
      end

      def report_spec_location?
        ENV['TRUNK_REPORT_SPEC_LOCATION'] == 'true'
      end

      def command_line
        "#{$PROGRAM_NAME} #{ARGV.join(' ')}"
      end

      def run_counting_attempts(example)
        example.run
        # monitor attempts in the metadata
        attempt_number = example.metadata[:trunk_attempt_number]
        write_metadata(example.metadata, :trunk_attempt_number, attempt_number ? attempt_number + 1 : 0)
      end

      # Sets a trunk_ metadata key, and its deprecated unprefixed name too.
      def write_metadata(metadata, key, value)
        metadata[key] = value
        deprecated_key = DEPRECATED_METADATA_KEYS[key]
        metadata[deprecated_key] = value if deprecated_key
      end

      def escape(str)
        str.dump[1..-2]
      end

      def strip_ansi_codes(text)
        text.to_s.gsub(ANSI_ESCAPE_PATTERN, '')
      end

      # The escaped file path and the dotted classname derived from it.
      def file_and_classname(example)
        file = escape(location(example).first)
        [file, file.sub(%r{\.[^/.]+\Z}, '').gsub('/', '.').gsub(/\A\.+|\.+\Z/, '')]
      end

      # The file and line the example is reported at. With TRUNK_REPORT_SPEC_LOCATION, an example
      # defined outside its spec file is reported at the line in the spec that brought it in.
      def location(example)
        file, line = rspec_location(example)
        [repo_relative(file), line]
      end

      def rspec_location(example)
        metadata = example.metadata
        file = metadata[:rerun_file_path]
        return [metadata[:file_path], metadata[:line_number]] if !report_spec_location? || metadata[:file_path] == file

        [file, inclusion_line(metadata, file) || group_line(example, file) || metadata[:line_number]]
      end

      # RSpec gives a file outside the working directory as an absolute path, which would put the
      # host's checkout path into the test's id. No ./ prefix, which would collide with RSpec's paths.
      def repo_relative(file, root = nil)
        return file unless file && File.absolute_path?(file)

        root ||= repo_root
        root ? relative_to(file, root) : file
      end

      def relative_to(file, root)
        relative = Pathname.new(real_path(file)).relative_path_from(root).to_s
        relative.start_with?('../') ? file : relative
      rescue ArgumentError
        file
      end

      def repo_root
        return @repo_root if defined?(@repo_root)

        root = ENV.fetch('TRUNK_REPO_ROOT', '').strip
        root = IO.popen(%w[git rev-parse --show-toplevel], err: File::NULL, &:read).strip if root.empty?
        @repo_root = root.empty? ? nil : real_path(File.expand_path(root))
      rescue SystemCallError
        @repo_root = nil
      end

      def real_path(path)
        File.realpath(path)
      rescue SystemCallError
        path
      end

      def inclusion_line(metadata, file)
        Array(metadata[:shared_group_inclusion_backtrace]).reverse_each do |frame|
          path, line = frame.inclusion_location.to_s.sub(/:in .+\z/m, '').match(/\A(.+):(\d+)\z/)&.captures
          return line.to_i if path && RSpec::Core::Metadata.relative_path(path) == file
        end
        nil
      end

      def group_line(example, file)
        group = example.example_group.parent_groups.find { |parent| parent.metadata[:file_path] == file }
        group&.metadata&.fetch(:line_number)
      end

      def parent_name(example)
        name = description(example.example_group.metadata)
        name.empty? ? 'rspec' : name
      end

      # The example's full_description, rebuilt with .description at every level.
      def full_description(example)
        group = group_full_description(example.example_group.metadata)
        own = description(example.metadata)
        group.empty? ? own : "#{group} #{own}"
      end

      # RSpec's metadata[:description], rebuilt from metadata[:description_args].
      # RSpec turns those args into text with #to_s, which for an object without its
      # own #to_s, or an anonymous class, includes its memory address. That gives the
      # test a new name, and so a new id, on every run. Those args are named by class
      # instead. Generated descriptions (`it { is_expected.to ... }`) have no args and
      # are used as RSpec built them.
      def description(metadata)
        parent, child = metadata[:description_args]
        return metadata[:description].to_s if metadata[:description_args].empty?
        return description_arg(parent) unless child
        return description_arg(child) if description_arg(parent) == ''

        description_arg(parent) + description_separator(parent, child) + description_arg(child)
      end

      def group_full_description(metadata)
        parent = metadata[:parent_example_group]
        return description(metadata) unless parent

        group_full_description(parent) +
          description_separator(parent[:description_args].last, metadata[:description_args].first) +
          description(metadata)
      end

      # As in RSpec: `describe Foo, '#bar'` is "Foo#bar", not "Foo #bar".
      def description_separator(parent_arg, child_arg)
        parent_arg.is_a?(Module) && /^(?:#|::|\.)/.match?(child_arg.to_s) ? '' : ' '
      end

      def description_arg(arg)
        if core_is_a?(arg, Module)
          module_description(arg, arg.to_s)
        elsif default_to_s?(arg)
          klass = core_call(arg, :class)
          "#<#{module_description(klass, MODULE_TO_S.bind_call(klass))}>"
        else
          arg.to_s
        end
      end

      def anonymous_module_name(mod)
        return '#<Module>' unless core_is_a?(mod, Class)

        superclass = CLASS_SUPERCLASS.bind_call(mod)
        superclass = CLASS_SUPERCLASS.bind_call(superclass) while superclass && module_name(superclass).nil?
        superclass ? "#<Class < #{module_name(superclass)}>" : '#<Class>'
      end

      # `described` is the module's #to_s, which is RSpec's (and so 0.16.1's) name for it,
      # kept unless it has an address in it.
      def module_description(mod, described)
        return described unless MEMORY_ADDRESS.match?(described)

        name = module_name(mod)
        name.nil? || name.empty? ? anonymous_module_name(mod) : name
      end

      def module_name(mod)
        core_call(mod, :name)
      end

      # The arg's own method when it works as core's does, else core's: a class may define
      # .name for something else (private, or taking arguments).
      def core_call(obj, method_name)
        core, type = CORE_METHODS.fetch(method_name)
        value = obj.public_send(method_name)
        value.is_a?(type) ? value : core.bind_call(obj)
      rescue StandardError, NotImplementedError
        core.bind_call(obj)
      end

      def core_is_a?(obj, type)
        KERNEL_IS_A.bind_call(obj, type)
      rescue TypeError # a BasicObject
        false
      end

      # Kernel's method, so an object whose own #method means something else
      # (e.g. an HTTP request's verb) is still checked.
      def default_to_s?(arg)
        Kernel.instance_method(:method).bind_call(arg, :to_s).owner == Kernel
      rescue TypeError # a BasicObject
        false
      end
    end

    # ANSI colors for the gem's console output, without patching String.
    module Colors
      module_function

      def colorize(text, color_code)
        "\e[#{color_code}m#{text}\e[0m"
      end

      def red(text)
        colorize(text, 31)
      end

      def green(text)
        colorize(text, 32)
      end

      def yellow(text)
        colorize(text, 33)
      end
    end

    # Run is the state shared by every example in this RSpec process: the test
    # report (cached in memory so we can add to it as we go and reduce the number
    # of API calls), and whether quarantining turned out to be unavailable, so
    # that's only announced once.
    class Run
      attr_reader :report

      def initialize(report = TestReport.new('rspec', Trunk.command_line, nil))
        @report = report
        @quarantining_disabled = false
        @lookup_failed = false
        @abort_failures = {}.compare_by_identity
        @quarantined_failures = {}.compare_by_identity
      end

      def quarantining_disabled?
        @quarantining_disabled
      end

      def lookup_failed?
        @lookup_failed
      end

      def abort_remaining?
        lookup_failed? && Trunk.quarantine_query_failure_exit?
      end

      def abort_failure(example)
        @abort_failures[example]
      end

      def start_attempt(example)
        @quarantined_failures.delete(example)
      end

      # Whether a failure of `example` with `exception` is quarantined. If the
      # quarantine machinery itself blows up, the failure must stand.
      def quarantine?(example, exception)
        # A replayed abort failure didn't happen on this attempt, so it can't be quarantined.
        return false if abort_failure(example).equal?(exception)
        return false if Trunk.disable_quarantining?

        check_quarantine(example, exception)
      rescue StandardError => e
        puts Colors.yellow("Quarantine check errored (#{e.class}: #{e.message}), treating test as not quarantined")
        false
      end

      private

      # trunk-ignore(rubocop/Metrics/AbcSize,rubocop/Metrics/MethodLength,rubocop/Metrics/CyclomaticComplexity)
      def check_quarantine(example, exception)
        file, classname = Trunk.file_and_classname(example)
        unless quarantining_disabled?
          puts Colors.yellow("Test failed, checking if it can be quarantined: `#{example.location}`")
        end
        result = report.is_quarantined(example.trunk_id, Trunk.full_description(example), Trunk.parent_name(example),
                                       classname, file)

        if result.quarantine_lookup_failed
          unless lookup_failed?
            puts Colors.yellow('Failed to check quarantining status, no failures will be quarantined')
            reason = report.quarantine_lookup_error
            puts Colors.yellow("  Reason: #{reason}") if reason
            @lookup_failed = true
          end
          abort_run(example, exception) if Trunk.quarantine_query_failure_exit?
          false
        elsif result.quarantining_disabled_for_repo
          unless quarantining_disabled?
            puts Colors.yellow('Quarantining is disabled for this test collection, no failures will be quarantined')
            @quarantining_disabled = true
          end
          false
        elsif result.test_is_quarantined
          record_quarantined(example, exception)
          puts Colors.green("Test is quarantined, overriding exception: #{exception}")
          true
        else
          puts Colors.red('Test is not quarantined, continuing')
          false
        end
      end

      def abort_run(example, exception)
        puts Colors.red('Quarantine lookup failed, exiting early')
        # The first: a replay's after hooks raise their own errors again anyway.
        @abort_failures[example] ||= exception
        RSpec.world.wants_to_quit = true
      end

      def record_quarantined(example, exception)
        failures = (@quarantined_failures[example] ||= []) << exception
        recorded = failures.one? ? exception : RSpec::Core::MultipleExceptionError.new(*failures)
        Trunk.write_metadata(example.metadata, :trunk_quarantined_exception, recorded)
      end
    end

    # Prepended to RSpec::Core::Example. RSpec uses the existence of an exception
    # to determine if the test failed, so #set_exception is where we capture the
    # exception and decide whether to fail the test or not.
    module ExampleExtension
      # trunk-ignore(rubocop/Naming/AccessorMethodName)
      def set_exception(exception)
        return super unless quarantine_candidate?(exception)
        return super unless Trunk.current_run&.quarantine?(self, exception)

        nil
      end

      def trunk_id
        "trunk:#{id}-#{location}" if trunk_description_generated?
      end

      private

      def assign_generated_description
        Trunk.write_metadata(metadata, :trunk_is_description_generated, trunk_description_generated?)
        super
      end

      def trunk_description_generated?
        cached = metadata[:trunk_is_description_generated]
        return cached unless cached.nil?

        description == location_description
      end

      def quarantine_candidate?(exception)
        # Pending stays green, except a fixed pending example is a real failure.
        return false if metadata[:pending] && !pending_example_fixed?(exception)

        !metadata[:retry_attempts]&.positive?
      end

      def pending_example_fixed?(exception)
        defined?(RSpec::Core::Pending::PendingExampleFixedError) &&
          exception.is_a?(RSpec::Core::Pending::PendingExampleFixedError)
      end
    end

    # RSpec fails the run when a before(:context) hook raises, even if every example's failure was
    # quarantined. A green status alone isn't enough: a pending example hides the error in its
    # pending_exception and still ends up :passed.
    module ExampleGroupExtension
      def run(reporter = RSpec::Core::NullReporter)
        passed = super
        return passed unless passed == false && Trunk.current_run

        examples = descendant_filtered_examples
        examples.any? && examples.all? do |example|
          example.metadata[:trunk_quarantined_exception] &&
            %i[passed pending].include?(example.execution_result.status)
        end
      end
    end

    # Formats failures for the report as plain text suitable for storage and the web UI.
    module FailureFormatter
      # A no-op colorizer passed to RSpec's ExceptionPresenter.
      module PlainColorizer
        module_function

        def wrap(text, _code_or_symbol)
          text
        end
      end

      module_function

      # Defer to RSpec's own ExceptionPresenter so the failure_message field matches
      # what users see in their RSpec console output (Failure/Error: <source line>,
      # the exception class and message, and any "Caused by:" chain).
      def message(exception, example)
        return '' unless exception

        presenter = RSpec::Core::Formatters::ExceptionPresenter.new(exception, example)
        Trunk.strip_ansi_codes(presenter.fully_formatted(nil, PlainColorizer))
      rescue StandardError
        legacy_message(exception)
      end

      # trunk-ignore(rubocop/Metrics/MethodLength,rubocop/Metrics/AbcSize)
      def backtrace(exception, example)
        return '' unless exception

        lines = backtrace_lines(exception, example)

        cause = exception.cause
        depth = 0
        while cause && depth < 10
          lines << ''
          lines << "Caused by: #{cause.class}: #{cause.message}"
          lines.concat(backtrace_lines(cause, example))
          cause = cause.cause
          depth += 1
        end

        result = lines.join("\n")
        # The exception presenter may choke on MultipleExceptionError, such as errors in before
        # and after hooks, so we fall back to the legacy formatter
        return legacy_backtrace(exception) if result.strip.empty?

        Trunk.strip_ansi_codes(result)
      rescue StandardError
        legacy_backtrace(exception)
      end

      def backtrace_lines(exception, example)
        presenter = RSpec::Core::Formatters::ExceptionPresenter.new(exception, example)
        Array(presenter.formatted_backtrace)
      rescue StandardError
        Array(exception.backtrace)
      end

      def legacy_message(exception)
        case exception
        when RSpec::Core::MultipleExceptionError
          messages = exception.all_exceptions.map { |e| "#{e.class}: #{e.message}" }
          Trunk.strip_ansi_codes("#{exception.class}: #{messages.join(' | ')}")
        else
          Trunk.strip_ansi_codes(exception.to_s)
        end
      end

      # trunk-ignore(rubocop/Metrics/MethodLength,rubocop/Metrics/AbcSize)
      def legacy_backtrace(exception)
        case exception
        when RSpec::Core::MultipleExceptionError
          Trunk.strip_ansi_codes(exception.all_exceptions.map do |e|
            if e.backtrace && !e.backtrace.empty?
              "#{e.class}: #{e.message}\n#{e.backtrace.join("\n")}"
            else
              "#{e.class}: #{e.message}"
            end
          end.join("\n\n"))
        else
          Trunk.strip_ansi_codes(exception.backtrace&.join("\n") || '')
        end
      end
    end

    # AnalyticsListener is an RSpec reporter listener that records each finished
    # example in the run's test report and submits the report at the end.
    class AnalyticsListener
      MAX_TEXT_FIELD_SIZE = 8_000

      def initialize(run)
        @run = run
      end

      # --dry-run reports every example as passed without running it.
      def example_finished(notification)
        add_test_case(notification.example) unless RSpec.configuration.dry_run?
      end

      # trunk-ignore(rubocop/Metrics/MethodLength,rubocop/Metrics/AbcSize,rubocop/Metrics/CyclomaticComplexity)
      def close(_notification)
        return if RSpec.configuration.dry_run?

        if Trunk.disable_quarantining?
          puts Colors.yellow('Note: TRUNK_DISABLE_QUARANTINING is set. Test failures were not quarantined.')
        end
        if @run.quarantining_disabled?
          puts Colors.yellow('Note: Quarantining is disabled for this test collection. ' \
                             'Test failures were not quarantined.')
        end
        if @run.lookup_failed?
          puts Colors.yellow('Note: Failed to check quarantining status. Test failures were not quarantined.')
        end

        if ENV['TRUNK_LOCAL_UPLOAD_DIR']
          saved = @run.report.try_save(ENV['TRUNK_LOCAL_UPLOAD_DIR'])
          if saved
            puts Colors.green('Local Flaky tests report generated')
          else
            puts Colors.red('Failed to generate local flaky tests report')
          end
        else
          published = @run.report.publish
          if published
            puts Colors.green('Flaky tests report upload complete')
          else
            puts Colors.red('Failed to publish flaky tests report')
          end
        end
      end

      # trunk-ignore(rubocop/Metrics/CyclomaticComplexity,rubocop/Metrics/AbcSize,rubocop/Metrics/MethodLength)
      def add_test_case(example)
        status, exception = status_and_exception(example)
        failure_message = ''
        backtrace = ''
        if exception
          failure_message = FailureFormatter.message(exception, example).strip
          backtrace = FailureFormatter.backtrace(exception, example).strip
        end
        failure_message = failure_message[0...MAX_TEXT_FIELD_SIZE] if failure_message.length > MAX_TEXT_FIELD_SIZE
        backtrace = backtrace[0...MAX_TEXT_FIELD_SIZE] if backtrace.length > MAX_TEXT_FIELD_SIZE
        # TODO: should we use concatenated string or alias when auto-generated description?
        name = Trunk.full_description(example)
        file, classname = Trunk.file_and_classname(example)
        line = Trunk.location(example).last
        started_at = example.execution_result.started_at.to_f
        finished_at = example.execution_result.finished_at.to_f

        attempt_number = example.metadata[:retry_attempts] || example.metadata[:trunk_attempt_number] || 0
        # set the status to failure, but mark it as quarantined
        is_quarantined = example.metadata[:trunk_quarantined_exception] ? true : false
        @run.report.add_test(example.trunk_id, name, classname, file, Trunk.parent_name(example), line, status,
                             attempt_number, started_at, finished_at, failure_message || '', backtrace || '',
                             is_quarantined)
      end

      # Determine the Trunk status to report for an example, plus the exception (if
      # any) whose message/backtrace should be recorded for it.
      #
      # `pending` examples need care because RSpec expresses their outcome as the
      # inverse of the body's pass/fail. A pending example's contract is "this is
      # expected to fail", so:
      #   - body still fails  -> expectation met     -> RSpec status :pending, build green
      #   - body now passes   -> expectation violated -> RSpec status :failed
      #                          (PendingExampleFixedError), build red
      # We report the outcome RSpec actually decided, which also matches the build
      # result:
      #   - skip / xit (never ran)     -> skipped
      #   - pending, body still failing -> success (expectation met)
      #   - pending, body now passing   -> failure (PendingExampleFixedError)
      # RSpec's own build pass/fail behavior is left untouched (see #set_exception).
      #
      # trunk-ignore(rubocop/Metrics/AbcSize,rubocop/Metrics/CyclomaticComplexity,rubocop/Metrics/MethodLength)
      def status_and_exception(example)
        result = example.execution_result
        quarantined_exception = example.metadata[:trunk_quarantined_exception]

        # A genuinely skipped example (`skip`/`xit`, or `skip` called from a hook or
        # body) never runs, so it has no real pass/fail outcome. RSpec still reports
        # it with status :pending, so detect skips explicitly -- and up front -- via
        # metadata[:skip] before interpreting any pending pass/fail semantics below.
        return [Status.new('skipped'), nil] if example.metadata[:skip]

        case result.status
        when :passed
          # A quarantined failure is recorded as :passed by RSpec (see #set_exception),
          # so report it as a failure but carry the original quarantined exception.
          quarantined_exception ? [Status.new('failure'), quarantined_exception] : [Status.new('success'), nil]
        when :failed
          # Includes a pending example whose body unexpectedly passed: RSpec reports it
          # as :failed with a PendingExampleFixedError (on example.exception) and breaks
          # the build (the pending expectation was violated), so it is a failure here too.
          [Status.new('failure'), example.exception || quarantined_exception]
        when :pending
          # A quarantined fixed-pending is left :pending but pending_fixed? -- still a
          # failure. Otherwise the pending "should fail" expectation was met -> success.
          if result.pending_fixed?
            [Status.new('failure'), quarantined_exception || example.exception]
          else
            [Status.new('success'), nil]
          end
        else
          [Status.new(result.status.to_s), example.exception || quarantined_exception]
        end
      end
    end
  end
end

RSpec::Trunk.setup
