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
    apple = %w[APPLE_CERTIFICATE APPLE_CERTIFICATE_PASSWORD APPLE_SIGNING_IDENTITY APPLE_ID APPLE_PASSWORD APPLE_TEAM_ID].to_h { |k| [k, "fake"] }
    updater = %w[TAURI_SIGNING_PRIVATE_KEY TAURI_SIGNING_PRIVATE_KEY_PASSWORD TAURI_UPDATER_PUBLIC_KEY PUBLIC_KEY].to_h { |k| [k, "fake"] }
    windows = %w[WINDOWS_CERTIFICATE WINDOWS_CERTIFICATE_PASSWORD WINDOWS_CERTIFICATE_THUMBPRINT WINDOWS_TIMESTAMP_URL].to_h { |k| [k, "fake"] }
    [{}, apple, updater, apple.merge(updater).merge(windows)].each do |credentials|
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
  def test_production_is_dispatch_only_and_uses_frozen_targets
    path = File.expand_path("../../../.github/workflows/desktop-production.yml", __dir__)
    workflow = YAML.safe_load(File.read(path))
    # Psych 3 parses the unquoted GitHub key "on" as boolean true.
    triggers = workflow["on"] || workflow.fetch(true)
    assert_equal ["workflow_dispatch"], triggers.keys
    jobs = workflow.fetch("jobs")
    assert_equal "inputs.mode == 'candidate'", jobs.fetch("reserve").fetch("if")
    assert_equal "reserve", jobs.fetch("build").fetch("needs")
    assert_equal "inputs.mode == 'promote'", jobs.fetch("verify").fetch("if")
    assert_equal "verify", jobs.fetch("publish").fetch("needs")
    assert_equal "read", workflow.fetch("permissions").fetch("contents")
    assert_equal "desktop-production", jobs.fetch("verify").fetch("environment")
    uploads = jobs.flat_map do |id, job|
      job.fetch("steps", []).select { |s| s["uses"].to_s.start_with?("actions/upload-artifact@") }
         .map { |s| [id, s.fetch("with").fetch("path")] }
    end
    assert_equal [["build", "release/native-${{ matrix.target }}.json"], ["verify", "promotion.json"]], uploads
    refute_includes File.read(path), "draft-snapshot"
    steps = jobs.fetch("build").fetch("steps")
    config = steps.find { |s| s["name"] == "Build production bytes" }.fetch("run")
    js = config.match(/node --input-type=module <<'JS'\n(.+?)\nJS/m)[1]
    %w[darwin windows].each do |target|
      Dir.mktmpdir do |dir|
        env = {"TARGET"=>target, "VERSION"=>"1.2.3", "PUBLIC_KEY"=>"test-only",
               "TIMESTAMP_URL"=>"https://example.invalid", "THUMBPRINT"=>"test",
               "GH_REPO"=>"rutofui/Tetituts"}
        out, status = Open3.capture2e(env, "node", "--input-type=module", "-", stdin_data: js, chdir: dir)
        assert status.success?, out
        result = JSON.parse(File.read(File.join(dir, "tauri.release.json")))
        assert_equal target == "darwin", result.dig("bundle","createUpdaterArtifacts")
        if target == "darwin"
          assert_equal "test-only", result.dig("plugins","updater","pubkey")
        else
          assert_empty result.fetch("plugins")
          assert_equal "test", result.dig("bundle","windows","certificateThumbprint")
        end
      end
    end
  end

end
