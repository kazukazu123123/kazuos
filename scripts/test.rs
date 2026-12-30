use super::{Options, Result, build, run};
use std::path::Path;

pub fn suite(root: &Path, out: &Path, mut opt: Options) -> Result<()> {
    let normal = build::compile(root, &opt, Some("selftest"))?;
    let original = (opt.memory, opt.cpus);
    let extra = if original == (1024, 4) {
        (256, 1)
    } else {
        (1024, 4)
    };
    for (memory, cpus) in [original, extra] {
        opt.memory = memory;
        opt.cpus = cpus;
        eprintln!("Boot test: {memory} MiB, {cpus} vCPUs");
        run::launch(out, &normal, &opt, Some("KAZUOS PASS boot"))?;
    }
    (opt.memory, opt.cpus) = original;
    eprintln!("Isolated page protection fault");
    let fault = build::compile(root, &opt, Some("fault"))?;
    run::launch(out, &fault, &opt, Some("KAZUOS PASS write-protect"))?;
    println!("KazuOS: 3/3 QEMU tests passed");
    Ok(())
}
