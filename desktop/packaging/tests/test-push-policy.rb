require "yaml"
require "open3"
require "json"
require "tmpdir"
require "minitest/autorun"

class PushPolicy < Minitest::Test
  def test_push_config_ignores_signing_credentials
    path = File.expand_path("../../../.github/workflows/desktop-release.yml", __dir__)
    source = File.read(path)
    workflow = YAML.safe_load(source)
    assert_equal({"contents" => "read"}, workflow.fetch("permissions"))
    refute_match(/secrets\.|contents: write|tauri-action|gh release|GH_TOKEN/, source)
    jobs = workflow.fetch("jobs")
    assert_equal %w[prepare build], jobs.keys
    build = jobs.fetch("build")
    assert_equal %w[universal-apple-darwin x86_64-pc-windows-msvc x86_64-unknown-linux-gnu], build.dig("strategy","matrix","include").map { |r| r["target"] }
    steps = build.fetch("steps")
    %w[Configure\ packages Build\ test\ packages Upload\ test\ packages\ to\ Actions].each do |name|
      refute steps.find { |step| step.fetch("name", "") == name }.fetch("if", false)
    end
    config = steps.find { |s| s["name"] == "Configure packages" }.fetch("run")
    apple = {"APPLE_CERTIFICATE" => "fake"}
    updater = {"TAURI_SIGNING_PRIVATE_KEY" => "fake", "PUBLIC_KEY" => "fake"}
    [{}, apple, updater, apple.merge(updater)].each do |credentials|
      Dir.mktmpdir do |dir|
        Dir.mkdir(File.join(dir, "desktop"))
        out, status = Open3.capture2e(credentials.merge("VERSION" => "1.2.3"), "bash", "-ec", config, chdir: dir)
        assert status.success?, out
        result = JSON.parse(File.read(File.join(dir, "desktop/tauri.release.json")))
        assert_equal false, result.dig("bundle","createUpdaterArtifacts")
        refute result.key?("plugins")
      end
    end
  end
end
