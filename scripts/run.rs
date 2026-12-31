use super::{Options, Result, build::Files, image};
use std::{
    env, fs,
    path::{Path, PathBuf},
    process::Command,
    thread,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

fn firmware(opt: &Options) -> Result<(PathBuf, PathBuf, PathBuf)> {
    let exe = if cfg!(windows) {
        "qemu-system-x86_64.exe"
    } else {
        "qemu-system-x86_64"
    };
    let qemu = opt
        .qemu
        .clone()
        .or_else(|| {
            let path = env::var_os("PATH").unwrap_or_default();
            env::split_paths(&path)
                .chain([
                    PathBuf::from(r"C:\Program Files\qemu"),
                    "/usr/bin".into(),
                    "/usr/local/bin".into(),
                ])
                .map(|dir| dir.join(exe))
                .find(|p| p.is_file())
        })
        .filter(|p| p.is_file())
        .ok_or("install QEMU or set --qemu PATH")?;
    match (&opt.code, &opt.vars) {
        (Some(c), Some(v)) if c.is_file() && v.is_file() => {
            return Ok((qemu, c.clone(), v.clone()));
        }
        (None, None) => {}
        _ => return Err("specify an existing pair: --code PATH --vars PATH".into()),
    }
    for dir in [
        qemu.parent().unwrap().join("share"),
        "/usr/share/OVMF".into(),
        "/usr/share/edk2/x64".into(),
        "/usr/share/edk2/ovmf".into(),
        "/usr/share/qemu".into(),
        "/usr/share/edk2-ovmf/x64".into(),
    ] {
        for (c, v) in [
            ("edk2-x86_64-code.fd", "edk2-i386-vars.fd"),
            ("OVMF_CODE_4M.fd", "OVMF_VARS_4M.fd"),
            ("OVMF_CODE.fd", "OVMF_VARS.fd"),
        ] {
            let (code, vars) = (dir.join(c), dir.join(v));
            if code.is_file() && vars.is_file() {
                return Ok((qemu, code, vars));
            }
        }
    }
    Err("install OVMF or set --code PATH --vars PATH".into())
}

fn drive(path: &Path) -> String {
    path.to_string_lossy().replace(',', ",,")
}

pub fn launch(out: &Path, files: &Files, opt: &Options, expected: Option<&str>) -> Result<()> {
    let (qemu, code, vars) = firmware(opt)?;
    let dir = out.join(format!(
        "vm-{}-{}",
        std::process::id(),
        SystemTime::now().duration_since(UNIX_EPOCH)?.as_millis()
    ));
    fs::create_dir(&dir)?;
    let nvram = dir.join("vars.fd");
    let disk = dir.join("boot.img");
    let log = dir.join("serial.log");
    // Do not inherit read-only template permissions on Linux.
    std::io::copy(
        &mut fs::File::open(vars)?,
        &mut fs::File::create_new(&nvram)?,
    )?;
    image::create(&disk, files, &opt.cmdline)?;
    eprintln!("Serial: {}", log.display());
    let mut cmd = Command::new(qemu);
    cmd.args([
        "-machine",
        "q35",
        "-m",
        &format!("{}M", opt.memory),
        "-smp",
        &opt.cpus.to_string(),
        "-nic",
        "none",
        "-no-reboot",
        "-monitor",
        "none",
    ])
    .arg("-drive")
    .arg(format!(
        "if=pflash,format=raw,unit=0,readonly=on,file={}",
        drive(&code)
    ))
    .arg("-drive")
    .arg(format!(
        "if=pflash,format=raw,unit=1,file={}",
        drive(&nvram)
    ))
    .arg("-drive")
    .arg(format!("format=raw,snapshot=on,file={}", drive(&disk)))
    .arg("-serial")
    .arg(format!("file:{}", log.display()));
    if opt.headless {
        cmd.args(["-display", "none"]);
    }
    let mut injection = if expected.is_some() {
        Some(super::input::Injection::attach(&mut cmd, &dir)?)
    } else {
        None
    };
    if expected.is_some() {
        cmd.args(["-device", "isa-debug-exit,iobase=0xf4,iosize=0x04"]);
    }
    let mut child = cmd.spawn().map_err(|err| {
        format!("cannot start QEMU: {err}; check --qemu and executable permissions")
    })?;
    let start = Instant::now();
    let timeout = opt
        .timeout
        .or((opt.smoke || expected.is_some()).then_some(Duration::from_secs(45)));
    let status = loop {
        if let Some(status) = child.try_wait()? {
            break status;
        }
        if let Some(test) = injection.as_mut()
            && let Err(err) = test.step(&mut child, &log)
        {
            child.kill()?;
            child.wait()?;
            return Err(err);
        }
        if opt.smoke
            && let Ok(data) = fs::read(&log)
            && String::from_utf8_lossy(&data)
                .lines()
                .any(|s| s.trim() == "KazuOS READY")
        {
            child.kill()?;
            child.wait()?;
            fs::remove_file(&disk)?;
            println!("{}", String::from_utf8_lossy(&data));
            return Ok(());
        }
        if timeout.is_some_and(|t| start.elapsed() >= t) {
            child.kill()?;
            child.wait()?;
            return Err(format!(
                "QEMU timeout; inspect {} or increase --timeout",
                log.display()
            )
            .into());
        }
        thread::sleep(Duration::from_millis(50));
    };
    if let Some(marker) = expected {
        let serial = fs::read(&log)?;
        let serial = String::from_utf8_lossy(&serial);
        println!("{serial}");
        if status.code() != Some(33) || !serial.lines().any(|line| line.trim() == marker) {
            return Err(format!(
                "expected {marker}, QEMU {status}; inspect {}",
                log.display()
            )
            .into());
        }
    } else if opt.smoke || !status.success() {
        return Err(format!("QEMU {status}; check firmware pair and disk").into());
    }
    fs::remove_file(&disk)?;
    Ok(())
}
