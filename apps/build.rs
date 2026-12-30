fn main() {
    println!("cargo:rerun-if-changed=../../crates/runtime/user.ld");
    if std::env::var("TARGET").as_deref() == Ok("x86_64-unknown-none") {
        println!(
            "cargo:rustc-link-arg=-T{}/../../crates/runtime/user.ld",
            env!("CARGO_MANIFEST_DIR")
        );
    }
}
