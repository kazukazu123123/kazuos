use super::{Options, Result};
#[path = "../crates/abi/src/apps.rs"]
mod apps;
use apps::{APPS, DRIVERS};
use std::{
    path::{Path, PathBuf},
    process::Command,
};
pub struct Files {
    pub loader: PathBuf,
    pub kernel: PathBuf,
    pub init: PathBuf,
    pub desktop: PathBuf,
    pub clients: Vec<(&'static str, PathBuf)>,
    pub drivers: Vec<(&'static str, PathBuf)>,
}

pub fn compile(root: &Path, opt: &Options, feature: Option<&str>) -> Result<Files> {
    let profile = if opt.release { "release" } else { "debug" };
    let target = root.join("target");
    let build = |package: &str, triple: &str, feature: Option<&str>| -> Result<PathBuf> {
        // A fault-injection build must never replace the regular ELF artifact.
        let target = if feature.is_some() {
            target.join("os-tests")
        } else {
            target.clone()
        };
        let mut cargo = Command::new(env!("CARGO"));
        cargo
            .current_dir(root)
            .args(["build", "-p", package, "--target", triple, "--target-dir"])
            .arg(&target);
        if package == "desktop" {
            for app in APPS {
                cargo.args(["-p", app]);
            }
            for driver in DRIVERS {
                cargo.args(["-p", driver]);
            }
            cargo
                .env("CARGO_PROFILE_DEV_OPT_LEVEL", "2")
                .env("CARGO_PROFILE_DEV_DEBUG", "0");
        }
        if matches!(package, "init" | "desktop") {
            // Prebuilt core uses the kernel code model and cannot join large-model LTO.
            cargo.env("CARGO_PROFILE_RELEASE_LTO", "off");
            cargo.env(
                "CARGO_ENCODED_RUSTFLAGS",
                "-Crelocation-model=static\x1f-Ccode-model=large",
            );
        }
        if opt.release {
            cargo.arg("--release");
        }
        if let Some(f) = feature {
            cargo.args(["--features", f]);
        }
        if !cargo.status()?.success() {
            return Err(format!(
                "{package} failed; check diagnostics and rustup target add {triple}"
            )
            .into());
        }
        Ok(target.join(triple).join(profile))
    };
    let ui = build(
        "desktop",
        "x86_64-unknown-none",
        feature.map(|_| "desktop/selftest"),
    )?;
    Ok(Files {
        loader: build("bootloader", "x86_64-unknown-uefi", None)?.join("bootloader.efi"),
        init: build("init", "x86_64-unknown-none", None)?.join("init"),
        desktop: ui.join("desktop"),
        clients: APPS.map(|name| (name, ui.join(name))).into(),
        drivers: DRIVERS.map(|name| (name, ui.join(name))).into(),
        kernel: build("kernel", "x86_64-unknown-none", feature)?.join("kernel"),
    })
}
