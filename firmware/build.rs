fn main() {
    embuild::espidf::sysenv::output();
    // See `__wrap_esp_panic_handler`.
    println!("cargo:rustc-link-arg-bins=-Wl,--wrap=esp_panic_handler");
}
