---
[package]
edition = "2024"
[dependencies]
cpio = "=0.5.0"
fatfs = { version = "=0.3.6", default-features = false, features = ["std", "alloc"] }
---
mod build;
mod image;
mod input;
mod iso;
mod run;
mod test;

use std::{env, fs, path::PathBuf, time::Duration};
type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;

struct Options {
    smoke: bool,
    release: bool,
    headless: bool,
    memory: u32,
    cpus: u16,
    qemu: Option<PathBuf>,
    code: Option<PathBuf>,
    vars: Option<PathBuf>,
    timeout: Option<Duration>,
    cmdline: String,
}

fn main() {
    if let Err(error) = execute() {
        eprintln!("KazuOS: {error}");
        std::process::exit(1);
    }
}

fn execute() -> Result<()> {
    let mut args = env::args().skip(1);
    let action = args
        .next()
        .ok_or("use cargo os-build, os-image, os-iso, os-run or os-test")?;
    let mut opt = Options {
        smoke: false,
        release: false,
        headless: action == "test",
        memory: 512,
        cpus: 1,
        qemu: None,
        code: None,
        vars: None,
        timeout: None,
        cmdline: String::new(),
    };
    while let Some(arg) = args.next() {
        let mut value = || {
            args.next()
                .ok_or_else(|| format!("missing value for {arg}"))
        };
        match arg.as_str() {
            "--release" => opt.release = true,
            "--headless" => opt.headless = true,
            "--smoke" if action == "run" => {
                opt.headless = true;
                opt.smoke = true;
            }
            "--memory" => opt.memory = value()?.parse()?,
            "--cpus" => opt.cpus = value()?.parse()?,
            "--qemu" => opt.qemu = Some(value()?.into()),
            "--code" => opt.code = Some(value()?.into()),
            "--vars" => opt.vars = Some(value()?.into()),
            "--timeout" => opt.timeout = Some(Duration::from_secs(value()?.parse()?)),
            "--cmdline" => opt.cmdline = value()?,
            "--help" => {
                println!(
                    "cargo os-{action} [--release] [--memory MiB] [--cpus N] [--headless] [--smoke] [--timeout seconds] [--cmdline TEXT] [--qemu PATH --code PATH --vars PATH]"
                );
                return Ok(());
            }
            _ => return Err(format!("unknown option {arg}; use --help").into()),
        }
    }
    if opt.memory < 128 || opt.cpus == 0 {
        return Err("use --memory >=128 and --cpus >=1".into());
    }
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .unwrap()
        .to_owned();
    let out = root
        .join("target/os")
        .join(if opt.release { "release" } else { "debug" });
    fs::create_dir_all(&out)?;
    if action == "test" {
        return test::suite(&root, &out, opt);
    }
    let files = build::compile(&root, &opt, None)?;
    match action.as_str() {
        "build" => Ok(()),
        "image" => image::create(&out.join("kazuos.img"), &files, &opt.cmdline),
        "iso" => iso::create(&out, &files, &opt.cmdline),
        "run" => run::launch(&out, &files, &opt, None),
        _ => Err("unknown action".into()),
    }
}
