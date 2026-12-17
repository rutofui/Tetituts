fn main() {
    #[cfg(target_os = "macos")]
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("macos") {
        println!("cargo:rerun-if-changed=src/folder_drop/finder_window.m");
        cc::Build::new()
            .file("src/folder_drop/finder_window.m")
            .flag("-fobjc-arc")
            .compile("tetituts_finder_window");
        for framework in ["Cocoa", "CoreServices", "ApplicationServices"] {
            println!("cargo:rustc-link-lib=framework={framework}");
        }
    }
}
