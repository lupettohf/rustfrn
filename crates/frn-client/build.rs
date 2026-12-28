fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    // Libraries come from the system folder only, not from one lying next to
    // the program, such as in a folder for downloads.
    if std::env::var("CARGO_CFG_TARGET_ENV").is_ok_and(|e| e == "msvc") {
        println!("cargo:rustc-link-arg-bins=/DEPENDENTLOADFLAG:0x800");
    }
}
