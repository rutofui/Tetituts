//! Generate the command permissions and capabilities separately for each
//! build. Release builds never read files left behind by a dev-hooks build.
use std::{fs, path::Path};

/// Package only runtime assets. Source and self-test pages use lib/ipc.js
/// to record calls and feed fixtures. Release pages import the same URL
/// and receive the native implementation directly.
fn copy_release_ui(from: &Path, out: &Path, relative: &Path) -> std::io::Result<()> {
    fs::create_dir_all(out.join(relative))?;
    for entry in fs::read_dir(from.join(relative))? {
        let entry = entry?;
        let name = entry.file_name();
        let path = relative.join(&name);
        if path == Path::new("lib/fixtures.js")
            || path == Path::new("lib/ipc.js")
            || path == Path::new("package.json")
            || (relative.as_os_str().is_empty() && name.to_string_lossy().starts_with("selftest."))
        {
            continue;
        }
        let kind = entry.file_type()?;
        if kind.is_dir() {
            copy_release_ui(from, out, &path)?;
        } else if kind.is_file() {
            let target = if path == Path::new("lib/native-ipc.js") {
                out.join("lib/ipc.js")
            } else {
                out.join(path)
            };
            fs::copy(entry.path(), target)?;
        } else {
            return Err(std::io::Error::other("Unexpected non-file in desktop/ui"));
        }
    }
    Ok(())
}

/// `TAURI_CONFIG` yang sudah dipasang pemanggil (mis. `tauri build --config ...`) digabung,
/// bukan ditimpa: hanya `build.frontendDist` yang diganti.
fn with_frontend_dist(existing: Option<&str>, dist: &str) -> String {
    let mut config: serde_json::Value = existing
        .map(|raw| serde_json::from_str(raw).expect("TAURI_CONFIG bukan JSON"))
        .unwrap_or_else(|| serde_json::json!({}));
    // `IndexMut` serde_json panik dengan pesan generik pada non-objek.
    let build_ok = config.get("build").is_none_or(serde_json::Value::is_object);
    assert!(
        config.is_object() && build_ok,
        "TAURI_CONFIG harus objek JSON dan `build` (bila ada) objek: {config}"
    );
    // Bentuk daftar memilih aset lokal secara eksplisit. String C:\… dibaca Tauri
    // sebagai URL berskema "c", sehingga halaman aplikasi hilang dari installer.
    config["build"]["frontendDist"] = serde_json::json!([dist]);
    config.to_string()
}

/// Daftar perintah + `identify_monitors`; berkas yang sama dibaca tes capability.
const APP_COMMANDS: &[&str] = include!("permissions/commands.rs");

/// Perintah khusus build dev-hooks (izin `allow-<perintah>` hanya boleh ada di build itu).
const DEV_COMMANDS: &[&str] = &["dev_fixtures", "selftest_ui_report", "selftest_ui_theme"];

/// `dev_fixtures` hanya ada (di manifest, capability, dan handler main.rs) pada fitur dev-hooks.
const DEV_CAPABILITY: &str = r#"{
  "identifier": "dev-hooks",
  "description": "Hanya build dev-hooks: jendela utama boleh memanggil dev_fixtures (ditulis build.rs, tidak dikomit).",
  "windows": ["main"],
  "permissions": ["allow-dev-fixtures"]
}
"#;

/// Hanya dev-hooks: laporan `--self-test ui`. Proses itu memuat selftest.html di jendela `main`;
/// perintahnya hanya terdaftar di invoke handler mode itu (selftest_ui.rs), bukan aplikasi biasa.
const SELFTEST_CAPABILITY: &str = r#"{
  "identifier": "dev-selftest",
  "description": "Hanya build dev-hooks: halaman self-test ui boleh mengirim laporan (ditulis build.rs, tidak dikomit).",
  "windows": ["main"],
  "permissions": ["allow-selftest-ui-report", "allow-selftest-ui-theme"]
}
"#;

fn main() {
    let dev = std::env::var_os("CARGO_FEATURE_DEV_HOOKS").is_some();
    let output = std::path::PathBuf::from(std::env::var_os("OUT_DIR").expect("OUT_DIR"));
    let capabilities = output.join("profile-capabilities");
    fs::create_dir_all(&capabilities).expect("create capabilities directory");
    for file in ["main.json", "main-zoom.json"] {
        println!("cargo:rerun-if-changed=capabilities/{file}");
        fs::copy(
            Path::new("capabilities").join(file),
            capabilities.join(file),
        )
        .expect("read capability");
    }
    let mut commands = APP_COMMANDS.to_vec();
    if dev {
        commands.extend_from_slice(DEV_COMMANDS);
        fs::write(capabilities.join("dev-hooks.json"), DEV_CAPABILITY)
            .expect("write dev capability");
        fs::write(capabilities.join("dev-selftest.json"), SELFTEST_CAPABILITY)
            .expect("write selftest capability");
    }
    let permissions = output.join("profile-commands.toml");
    let mut text = String::new();
    for command in commands {
        let id = command.replace('_', "-");
        for rule in ["allow", "deny"] {
            text.push_str(&format!(
                "[[permission]]
identifier = \"{rule}-{id}\"
commands.{rule} = [\"{command}\"]

"
            ));
        }
    }
    fs::write(&permissions, text).expect("write command permissions");
    let pattern = |path: &Path| -> &'static str {
        Box::leak(
            path.to_str()
                .expect("UTF-8 build directory")
                .replace('\\', "/")
                .into_boxed_str(),
        )
    };
    // Halaman `--self-test ui` (ui/selftest.*) hanya ditanam pada build dev-hooks. Build lain
    // menanam salinan ui/ tanpa berkas itu: `generate_context!` menggabungkan TAURI_CONFIG.
    println!("cargo:rerun-if-changed=ui");
    if !dev {
        let out = Path::new(&std::env::var("OUT_DIR").expect("OUT_DIR")).join("ui-release");
        if let Err(error) = fs::remove_dir_all(&out) {
            if error.kind() != std::io::ErrorKind::NotFound {
                panic!("Could not clear release UI directory: {error}");
            }
        }
        copy_release_ui(Path::new("ui"), &out, Path::new("")).expect("prepare production UI");
        let dist = out.to_str().expect("OUT_DIR UTF-8");
        let config = with_frontend_dist(std::env::var("TAURI_CONFIG").ok().as_deref(), dist);
        println!("cargo:rustc-env=TAURI_CONFIG={config}");
    }
    println!("cargo:rerun-if-env-changed=TAURI_CONFIG");
    println!("cargo:rerun-if-changed=permissions/commands.rs");
    println!("cargo:rerun-if-changed=build.rs");
    tauri_build::try_build(
        tauri_build::Attributes::new()
            .capabilities_path_pattern(pattern(&capabilities.join("*.json")))
            .app_manifest(
                tauri_build::AppManifest::new().permissions_path_pattern(pattern(&permissions)),
            ),
    )
    .expect("tauri-build gagal");
}
