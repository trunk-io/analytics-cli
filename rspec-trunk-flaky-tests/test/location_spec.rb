# frozen_string_literal: true

require 'rspec_trunk_flaky_tests'
require_relative '../spec/spec_helper'
require_relative 'support/location_helpers'
require 'rails/version'
require 'rswag/specs'
require 'rspec/core/sandbox'
require 'tmpdir'

# trunk-ignore(rubocop/Metrics/BlockLength)
RSpec.describe 'reported test location' do
  reported = ->(path) { RSpec::Trunk.repo_relative(RSpec::Core::Metadata.relative_path(path)) }
  spec_file = reported.call(__FILE__)
  helpers_file = reported.call(File.expand_path('support/location_helpers.rb', __dir__))
  rswag_file = reported.call(Rswag::Specs::ExampleGroupHelpers.instance_method(:run_test!).source_location.first)
  lines = {}

  # trunk-ignore(rubocop/Metrics/AbcSize,rubocop/Metrics/MethodLength)
  define_method(:locations) do
    examples = nil
    RSpec::Core::Sandbox.sandboxed do |_config|
      group = RSpec.describe('API') do
        extend Rswag::Specs::ExampleGroupHelpers
        shared_examples('shared', &LocationHelpers::SHARED_EXAMPLES)
        lines[:own] = __LINE__ + 1
        it('is its own') { expect(1).to eq(1) }
        lines[:it_behaves_like] = __LINE__ + 1
        it_behaves_like 'shared'
        context 'included' do
          lines[:include_examples] = __LINE__ + 1
          include_examples 'shared'
        end
        path('/users') do
          get('lists users') do
            lines[:response] = __LINE__ + 1
            response('200', 'ok') { run_test! }
          end
        end
      end
      group.run(RSpec::Core::NullReporter)
      examples = group.descendants.flat_map(&:examples)
    end
    examples.to_h { |example| [example.full_description, RSpec::Trunk.location(example)] }
  end

  around do |example|
    previous = ENV.fetch('TRUNK_REPORT_SPEC_LOCATION', nil)
    ENV['TRUNK_REPORT_SPEC_LOCATION'] = report_spec_location
    example.run
  ensure
    ENV['TRUNK_REPORT_SPEC_LOCATION'] = previous
  end

  context 'with TRUNK_REPORT_SPEC_LOCATION' do
    let(:report_spec_location) { 'true' }

    it 'reports each example at the spec line that brought it in' do
      expect(locations).to eq(
        'API is its own' => [spec_file, lines[:own]],
        'API behaves like shared is shared' => [spec_file, lines[:it_behaves_like]],
        'API included is shared' => [spec_file, lines[:include_examples]],
        'API /users get ok returns a 200 response' => [spec_file, lines[:response]]
      )
    end

    it 'derives the classname from the spec file' do
      example = nil
      RSpec::Core::Sandbox.sandboxed do |_config|
        group = RSpec.describe('API') do
          extend Rswag::Specs::ExampleGroupHelpers
          path('/users') { get('lists users') { response('200', 'ok') { run_test! } } }
        end
        example = group.descendants.flat_map(&:examples).first
      end
      classname = spec_file.delete_prefix('./').delete_suffix('.rb').tr('/', '.')
      expect(RSpec::Trunk.file_and_classname(example)).to eq([spec_file, classname])
    end
  end

  context 'without it' do
    let(:report_spec_location) { nil }

    it 'reports each example where it is defined' do
      expect(locations.values.map(&:first)).to eq([spec_file, helpers_file, helpers_file, rswag_file])
      expect(locations['API is its own']).to eq([spec_file, lines[:own]])
    end
  end
end

# trunk-ignore(rubocop/Metrics/BlockLength)
RSpec.describe 'reported test file' do
  let(:root) { File.realpath(Dir.mktmpdir) }

  after { FileUtils.rm_rf(root) }

  it 'gives a file under the repo from the repo root' do
    expect(RSpec::Trunk.repo_relative(File.join(root, 'app/spec/a_spec.rb'), root)).to eq('app/spec/a_spec.rb')
  end

  it 'leaves a file outside the repo absolute' do
    outside = File.join(File.dirname(root), 'elsewhere/a_spec.rb')
    expect(RSpec::Trunk.repo_relative(outside, root)).to eq(outside)
  end

  it 'leaves a path RSpec already made relative alone' do
    expect(RSpec::Trunk.repo_relative('./spec/a_spec.rb', root)).to eq('./spec/a_spec.rb')
  end

  it 'leaves the path absolute with no repo root' do
    allow(RSpec::Trunk).to receive(:repo_root).and_return(nil)
    absolute = File.join(root, 'spec/a_spec.rb')
    expect(RSpec::Trunk.repo_relative(absolute)).to eq(absolute)
  end

  it 'finds a file reached through a symlink under the repo' do
    FileUtils.mkdir_p(File.join(root, 'spec'))
    FileUtils.touch(File.join(root, 'spec/a_spec.rb'))
    link = "#{root}-link"
    File.symlink(root, link)
    expect(RSpec::Trunk.repo_relative(File.join(link, 'spec/a_spec.rb'), root)).to eq('spec/a_spec.rb')
  ensure
    FileUtils.rm_f(link)
  end

  it 'reports an example in a spec outside the working directory from the repo root' do
    allow(RSpec::Trunk).to receive(:repo_root).and_return(root)
    spec = File.join(root, 'spec/a_spec.rb')
    FileUtils.mkdir_p(File.dirname(spec))
    File.write(spec, "RSpec.describe('API') { it('works') { expect(1).to eq(1) } }\n")
    example = nil
    RSpec::Core::Sandbox.sandboxed do |_config|
      load spec
      example = RSpec.world.example_groups.first.examples.first
    end
    expect(RSpec::Trunk.location(example)).to eq(['spec/a_spec.rb', 1])
    expect(RSpec::Trunk.file_and_classname(example)).to eq(['spec/a_spec.rb', 'spec.a_spec'])
  end

  it 'does not look up the repo root for a relative path' do
    allow(RSpec::Trunk).to receive(:repo_root)
    RSpec::Trunk.repo_relative('./spec/a_spec.rb')
    expect(RSpec::Trunk).not_to have_received(:repo_root)
  end
end
