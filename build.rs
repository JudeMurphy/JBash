fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("macos") {
        // Darwin rejects smaller stack limits before exec with a custom Mach-O stack.
        println!("cargo:rustc-link-arg-bin=jbash=-Wl,-dead_strip_dylibs");
    }
}
