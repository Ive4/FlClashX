fn main() {
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("macos") {
        return;
    }

    for file in ["native/bridge.h", "native/network.m", "native/app.m"] {
        println!("cargo:rerun-if-changed={file}");
    }
    cc::Build::new()
        .files(["native/network.m", "native/app.m"])
        .flag("-fobjc-arc")
        .flag("-fblocks")
        .compile("flclash_macos_native");

    for framework in [
        "AppKit",
        "Foundation",
        "CoreFoundation",
        "SystemConfiguration",
        "ServiceManagement",
    ] {
        println!("cargo:rustc-link-lib=framework={framework}");
    }
}
