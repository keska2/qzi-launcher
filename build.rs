fn main() {
    // Icon, version information and manifest. tools/icon.py creates the file.
    println!("cargo:rerun-if-changed=assets/app.res");
    println!("cargo:rustc-link-arg-bins={}/assets/app.res", std::env::var("CARGO_MANIFEST_DIR").unwrap());
}
