fn main() {
    println!("cargo:rerun-if-changed=src/platform/macos_volume.m");
    println!("cargo:rerun-if-changed=src/platform/macos_menu.m");
    println!("cargo:rerun-if-changed=src/platform/macos_layout.m");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("macos") {
        cc::Build::new()
            .file("src/platform/macos_volume.m")
            .file("src/platform/macos_menu.m")
            .file("src/platform/macos_layout.m")
            .flag("-fobjc-arc")
            .compile("okom_macos_volume");
        println!("cargo:rustc-link-lib=framework=AppKit");
        println!("cargo:rustc-link-lib=framework=ServiceManagement");
    }
}
