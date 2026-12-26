fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("macos") {
        println!("cargo:rustc-link-arg-bin=jbash=-Wl,-dead_strip_dylibs,-fixup_chains");
        // A function call takes about 50 KB of stack. Memory is only used when touched.
        println!("cargo:rustc-link-arg-bin=jbash=-Wl,-stack_size,0x10000000");
    }
}
