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
    prepare = jobs.fetch("prepare")
    assert_includes prepare.fetch("if"), "(github.event_name == 'workflow_dispatch' && inputs.linux_smoke_only)"
    version = prepare.fetch("steps").find { |step| step["id"] == "version" }
    assert_equal "${{ fromJSON(needs.prepare.outputs.targets) }}", build.dig("strategy","matrix","include")
    {"false" => %w[universal-apple-darwin x86_64-pc-windows-msvc x86_64-unknown-linux-gnu],
     "true" => %w[x86_64-unknown-linux-gnu]}.each do |linux_only, targets|
      Dir.mktmpdir do |dir|
        output = File.join(dir, "output")
        env = version.fetch("env").merge("GITHUB_OUTPUT"=>output, "GITHUB_RUN_NUMBER"=>"1",
                                         "LINUX_ONLY"=>linux_only, "ALPHA_VERSION"=>"")
        out, status = Open3.capture2e(env, "bash", "-ec", version.fetch("run"), chdir: File.expand_path("../../..", __dir__))
        assert status.success?, out
        assert_includes File.readlines(output, chomp: true), "mode=test"
        matrix = File.readlines(output).find { |line| line.start_with?("targets=") }.delete_prefix("targets=")
        assert_equal targets, JSON.parse(matrix).map { |r| r.fetch("target") }
      end
    end
    steps = build.fetch("steps")
    ui_check = steps.find_index { |s| s["run"].to_s.include?("verify_ui_assets.py") }
    assert_operator ui_check, :>, steps.find_index { |s| s["name"] == "Build test packages" }
    assert_operator ui_check, :<, steps.find_index { |s| s["name"] == "Upload test packages to Actions" }
    assert_includes steps[ui_check]["run"], "--universal"
    %w[Configure\ packages Build\ test\ packages].each do |name|
      refute steps.find { |step| step.fetch("name", "") == name }.fetch("if", false)
    end
    assert_equal "${{ !inputs.linux_smoke_only }}", steps.find { |step| step["name"] == "Upload test packages to Actions" }.fetch("if")
    config = steps.find { |s| s["name"] == "Configure packages" }.fetch("run")
    apple = %w[APPLE_CERTIFICATE APPLE_CERTIFICATE_PASSWORD APPLE_SIGNING_IDENTITY APPLE_ID APPLE_PASSWORD APPLE_TEAM_ID].to_h { |k| [k, "fake"] }
    updater = %w[TAURI_SIGNING_PRIVATE_KEY TAURI_SIGNING_PRIVATE_KEY_PASSWORD TAURI_UPDATER_PUBLIC_KEY PUBLIC_KEY].to_h { |k| [k, "fake"] }
    windows = %w[WINDOWS_CERTIFICATE WINDOWS_CERTIFICATE_PASSWORD WINDOWS_CERTIFICATE_THUMBPRINT WINDOWS_TIMESTAMP_URL].to_h { |k| [k, "fake"] }
    [{}, apple, updater, apple.merge(updater).merge(windows)].each do |credentials|
      Dir.mktmpdir do |dir|
        Dir.mkdir(File.join(dir, "desktop"))
        out, status = Open3.capture2e(credentials.merge("VERSION" => "1.2.3", "PACKAGE_MODE" => "test"), "bash", "-ec", config, chdir: dir)
        assert status.success?, out
        result = JSON.parse(File.read(File.join(dir, "desktop/tauri.release.json")))
        assert_equal "Tetituts-QA", result.fetch("productName")
        assert_equal "tetituts-qa", result.fetch("mainBinaryName")
        assert_equal "local.tetituts.desktop.qa", result.fetch("identifier")
        assert_equal false, result.dig("bundle","createUpdaterArtifacts")
        refute result.key?("plugins")
      end
    end
  end
  def test_regular_identity_requires_manual_alpha_on_main
    path = File.expand_path("../../../.github/workflows/desktop-release.yml", __dir__)
    jobs = YAML.safe_load(File.read(path)).fetch("jobs")
    version = jobs.fetch("prepare").fetch("steps").find { |s| s["id"] == "version" }
    build = jobs.fetch("build")
    assert_equal "${{ needs.prepare.outputs.mode }}", build.dig("env", "PACKAGE_MODE")
    config = build.fetch("steps").find { |s| s["name"] == "Configure packages" }.fetch("run")
    Dir.mktmpdir do |dir|
      Dir.mkdir(File.join(dir, "desktop"))
      output = File.join(dir, "output")
      env = version.fetch("env").merge("GITHUB_OUTPUT"=>output, "GITHUB_EVENT_NAME"=>"workflow_dispatch",
                                       "GITHUB_REF"=>"refs/heads/main", "LINUX_ONLY"=>"false", "ALPHA_VERSION"=>"0.1.34")
      [{"GITHUB_EVENT_NAME"=>"push"}, {"GITHUB_REF"=>"refs/heads/other"}, {"LINUX_ONLY"=>"true"},
       {"ALPHA_VERSION"=>"1.2.3-alpha"}, {"ALPHA_VERSION"=>"1.2.65536"}, {"ALPHA_VERSION"=>"1.2.3\nmode=test"}].each do |bad|
        _, status = Open3.capture2e(env.merge(bad), "bash", "-ec", version.fetch("run"), chdir: dir)
        refute status.success?, bad.inspect
      end
      out, status = Open3.capture2e(env, "bash", "-ec", version.fetch("run"), chdir: dir)
      assert status.success?, out
      values = File.readlines(output, chomp: true).to_h { |line| line.split("=", 2) }
      assert_equal "alpha", values.fetch("mode")
      assert_equal "0.1.34", values.fetch("version")
      assert_equal 3, JSON.parse(values.fetch("targets")).size
      out, status = Open3.capture2e({"PACKAGE_MODE"=>values["mode"], "VERSION"=>values["version"]},
                                   "bash", "-ec", config, chdir: dir)
      assert status.success?, out
      result = JSON.parse(File.read(File.join(dir, "desktop/tauri.release.json")))
      assert_equal "0.1.34", result.fetch("version")
      assert_equal false, result.dig("bundle", "createUpdaterArtifacts")
      assert_empty result.keys & %w[productName mainBinaryName identifier plugins]
    end
  end

  def test_production_is_dispatch_only_and_uses_frozen_targets
    path = File.expand_path("../../../.github/workflows/desktop-production.yml", __dir__)
    workflow = YAML.safe_load(File.read(path))
    # Psych 3 parses the unquoted GitHub key "on" as boolean true.
    triggers = workflow["on"] || workflow.fetch(true)
    assert_equal ["workflow_dispatch"], triggers.keys
    delivery = triggers.dig("workflow_dispatch","inputs","windows_delivery")
    assert_equal "manual", delivery.fetch("default")
    assert_equal %w[manual updater], delivery.fetch("options")
    jobs = workflow.fetch("jobs")
    assert_equal "inputs.mode == 'candidate'", jobs.fetch("reserve").fetch("if")
    assert_equal %w[reserve sign], jobs.fetch("build").fetch("needs")
    assert_equal "compile", jobs.fetch("sign").fetch("needs")
    assert_equal %w[authorize reserve], jobs.fetch("compile").fetch("needs")
    refute_includes jobs.fetch("compile").to_json, "secrets."
    assert_includes jobs.fetch("compile").to_json, "--no-bundle"
    compile = jobs.fetch("compile").fetch("steps").map { |step| step["run"] }.compact.join("\n")
    assert_operator compile.index("verify_ui_assets.py"), :>, compile.index("--no-bundle")
    assert_operator compile.index("verify_ui_assets.py"), :<, compile.index("cp \"target/$TRIPLE")
    assert_includes compile, "--universal"
    refute_includes jobs.fetch("sign").to_json, "tauri.js build"
    assert_includes jobs.fetch("sign").to_json, "tauri.js bundle"
    assert_equal "inputs.mode == 'promote'", jobs.fetch("verify").fetch("if")
    assert_equal "verify", jobs.fetch("publish").fetch("needs")
    assert_equal "read", workflow.fetch("permissions").fetch("contents")
    assert_equal "desktop-production", jobs.fetch("verify").fetch("environment")
    uploads = jobs.flat_map do |id, job|
      job.fetch("steps", []).select { |s| s["uses"].to_s.start_with?("actions/upload-artifact@") }
         .map { |s| [id, s.fetch("with").fetch("path")] }
    end
    assert_equal [["compile", "unsigned/"], ["sign", "release/"], ["build", "release/native-${{ matrix.target }}.sha256"], ["verify", "promotion.json"]], uploads
    refute_includes File.read(path), "draft-snapshot"
    steps = jobs.fetch("build").fetch("steps")
    upload = steps.find { |step| step["name"] == "Upload verified packages directly to the reserved draft" }
    encode = upload.fetch("run").match(/encoded=\$\(([^\n]+)\)/).captures.first
    encoded, status = Open3.capture2e({"name" => "Tetituts test+.exe"}, "bash", "-ec", encode)
    assert status.success?, encoded
    assert_equal "Tetituts%20test%2B.exe", encoded
    config = jobs.fetch("sign").fetch("steps").find { |s| s["name"] == "Bundle and sign compiled bytes" }.fetch("run")
    js = config.match(/node --input-type=module <<'JS'\n(.+?)\nJS/m)[1]
    %w[darwin windows].product(%w[manual updater]).each do |target, delivery|
      Dir.mktmpdir do |dir|
        env = {"TARGET"=>target, "WINDOWS_DELIVERY"=>delivery, "VERSION"=>"1.2.3", "PUBLIC_KEY"=>"test-only",
               "TIMESTAMP_URL"=>"https://example.invalid", "THUMBPRINT"=>"test",
               "GH_REPO"=>"rutofui/Tetituts"}
        out, status = Open3.capture2e(env, "node", "--input-type=module", "-", stdin_data: js, chdir: dir)
        assert status.success?, out
        result = JSON.parse(File.read(File.join(dir, "tauri.release.json")))
        windows_update = target == "windows" && delivery == "updater"
        assert_equal windows_update ? ["windows-update"] : [], result.dig("build","features")
        updater = target == "darwin" || delivery == "updater"
        assert_equal updater, result.dig("bundle","createUpdaterArtifacts")
        if updater
          assert_equal "test-only", result.dig("plugins","updater","pubkey")
          assert_equal ["https://github.com/rutofui/Tetituts/releases/latest/download/latest.json"], result.dig("plugins","updater","endpoints")
        else
          assert_empty result.fetch("plugins")
        end
        assert_equal "test", result.dig("bundle","windows","certificateThumbprint") if target == "windows"
      end
    end
  end

end
