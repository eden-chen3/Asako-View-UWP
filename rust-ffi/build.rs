fn main() {
    // Guarantee /APPCONTAINER on the cdylib regardless of the caller's cwd.
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows")
        && std::env::var("CARGO_CFG_TARGET_ENV").as_deref() == Ok("msvc")
    {
        println!("cargo:rustc-cdylib-link-arg=/APPCONTAINER");
    }
}
