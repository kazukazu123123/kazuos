fn main() {
    println!("cargo:rerun-if-changed=kernel.ld");
    if std::env::var("TARGET").as_deref() == Ok("x86_64-unknown-none") {
        println!(
            "cargo:rustc-link-arg=-T{}/kernel.ld",
            env!("CARGO_MANIFEST_DIR")
        );
    }
}
