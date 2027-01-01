# Development and testing

## Environment

Work from the repository root. rustup selects the nightly toolchain, rust-src, llvm-tools, rustfmt, clippy, and two targets from `rust-toolchain.toml`. The first run needs to fetch the toolchain and crates.io dependencies. The development tools are written in Rust; no external FAT utilities or shell scripts are needed.

| Host | Requirements |
| --- | --- |
| Windows x64 | rustup (MSVC), the C++ workload and Windows SDK from Visual Studio Build Tools, and QEMU for Windows. `C:\Program Files\qemu` is also searched even if it is not on PATH |
| Linux x86-64 | rustup, a host linker, QEMU, and OVMF. Example packages on Debian-based systems are `build-essential qemu-system-x86 ovmf`. Running on Linux is unverified |

```sh
rustup show active-toolchain
rustup target list --installed
cargo -Z help
cargo check --workspace
```

If targets are missing, run `rustup target add x86_64-unknown-uefi x86_64-unknown-none`. The verified environment is Windows x64, Cargo 1.102.0-nightly, and QEMU 11.1.0. The nightly toolchain is not pinned to a date.

## Commands

```sh
cargo os-build
cargo os-build --release
cargo os-run
cargo os-run --release
cargo os-run --memory 1024 --cpus 4
cargo os-run --headless
cargo os-run --smoke --timeout 30
cargo os-test
cargo os-test --release --memory 256 --cpus 2
cargo os-image
cargo os-image --release
cargo os-iso
cargo os-iso --release
```

- The aliases in `.cargo/config.toml` run `cargo -Zscript scripts/os.rs <action>`. They use an embedded manifest and shared Rust modules, and pass arguments through to the script unchanged. Cargo Script's own compile cache is managed by Cargo.
- build compiles the UEFI bootloader, init, desktop, each GUI app, the RTC driver, and the kernel. The normal outputs are `target/x86_64-unknown-uefi/<profile>/bootloader.efi` and `init`, `desktop`, `notes`, `calculator`, `paint`, `taskmgr`, `files`, `klogviewer`, `launcher`, `rtc`, and `kernel` under `target/x86_64-unknown-none/<profile>/`. User ELFs use the shared `crates/runtime/user.ld` and the large code model through `apps/build.rs` and `drivers/build.rs`. Because their code model differs from the prebuilt core, LTO is disabled for user ELFs. To limit rendering cost, the desktop and GUI apps are optimized even in debug builds. The GUI ASCII glyphs are the X11 7x14 bitmap (public domain) included in `crates/gui/src/font.rs`. No host fonts are needed. Use os-build rather than a standalone `cargo build -p init`. Test ELFs are kept separate in `target/os-tests/`.
- image creates a single FAT volume at `target/os/<profile>/kazuos.img`, in raw format without a GPT. It contains `EFI/BOOT/BOOTX64.EFI`, `KERNEL.ELF`, `INITRD.CPIO`, and `CMDLINE.TXT` (the kernel command line, empty unless `--cmdline TEXT` is given to os-image, os-iso or os-run; no flags are defined yet, the kernel only stores and logs it). The last file is an uncompressed newc archive created by `scripts/image.rs`, containing the apps `bin/init.kxe`, `bin/desktop.kxe`, `bin/notes.kxe`, `bin/calculator.kxe`, `bin/paint.kxe`, `bin/taskmgr.kxe`, `bin/files.kxe`, `bin/klogviewer.kxe` and `bin/launcher.kxe`, plus the driver `drv/rtc.kdm`. Every program carries a 16-byte header (KXE magic for apps, KDM for drivers, version 1, ELF offset) that the kernel loader verifies. The boot ABI 4 loader, kernel, and archive are regenerated as a set. run and test create their own VM-specific images, so image does not need to be run beforehand.
- iso creates a UEFI-bootable ISO 9660 image at `target/os/<profile>/kazuos.iso` with an El Torito UEFI boot image. The boot image is the same FAT volume os-image writes, containing `EFI/BOOT/BOOTX64.EFI`, `KERNEL.ELF`, and `INITRD.CPIO`; the ISO file system also lists those files, with the boot image at `EFI/BOOT/BOOT.IMG`. The ISO writer is `scripts/iso.rs`; no external ISO tools are needed. Boot it as a CD-ROM, for example with QEMU `-cdrom target/os/release/kazuos.iso`.
- run defaults to q35, 512 MiB, and 1 vCPU. Memory is specified in MiB, with a minimum of 128. Even when multiple CPUs are enumerated, execution is on the BSP only. headless only hides the display; the GOP and desktop remain. smoke runs headless, checks for the READY line, and then stops only that child VM. A normal run does not exit automatically.
- The serial log and VARS are `target/os/<profile>/vm-<pid>-<time>/serial.log` and `vars.fd`. Their paths are shown at startup. When a VM exits normally, only the disposable boot.img is removed. The default deadline for test and smoke is 45 seconds per VM. A normal run can also take `--timeout <seconds>`; reaching the deadline is treated as a failure.

## Firmware

CODE is connected read-only as pflash unit 0, and VARS is copied fresh for each VM and connected as unit 1. `-bios` is not used. Firmware is searched for in the share directory next to the QEMU binary, and on Linux in `/usr/share/OVMF`, `/usr/share/edk2/x64`, and similar locations. If it cannot be detected automatically, specify it as follows. Choose CODE and VARS as a pair from the same series with the same size configuration.

```text
cargo os-run --qemu "C:\Program Files\qemu\qemu-system-x86_64.exe" --code "C:\Program Files\qemu\share\edk2-x86_64-code.fd" --vars "C:\Program Files\qemu\share\edk2-i386-vars.fd"
cargo os-run --qemu /usr/bin/qemu-system-x86_64 --code /usr/share/OVMF/OVMF_CODE_4M.fd --vars /usr/share/OVMF/OVMF_VARS_4M.fd
```

## Testing and troubleshooting

1. `cargo test --workspace` checks, on the host, ELF truncation, invalid ranges, permissions and entry points, CPIO truncation, duplication and invalid fields, and GUI library clipping and compositing, among other things. It does not run the kernel.
2. `cargo os-test` boots in the specified configuration and in 1024 MiB / 4 vCPU (or 256 MiB / 1 vCPU if that duplicates the specified configuration). It checks boot information, physical page overlap, freeing and reservation protection, mapping, translation, unmapping and permissions, heap freeing, alignment and capacity overflow, timer interrupts and monotonic time, and GOP drawing readback.
3. It verifies thread preemption, sleep and join, Mutex contention, semaphore notification, ELF execution under a separate CR3 and IPC, and the frame count after exit. The test VM's QMP is limited to the child process's standard input and output. After `KAZUOS INPUT READY`, it clicks the taskbar Start button and then Notes in the launcher window, waiting for each launch in the serial log, sends an A press and release, a mouse move of (12, -7), and a left button press and release, and the guest verifies these through IRQs and `/dev/input/*`. In addition to physical key delivery to Notes, it generates input events inside the test compositor and verifies dragging, closing, launcher toggling from the Start button, press cancellation inside the launcher, taskbar order and paging, the glyphs for Calculator's 7 * 6 = 42, minimizing, a Paint line, and focus movement. It also checks Task Manager's protected rows, ending Paint and Task Manager itself with End task, the PID change and drawing initialization on relaunch, rejection of an end request with an old PID, and memory reclamation when all apps have ended. It further checks the idle / init display, multiple launches of the same ELF with independent drawing and CPU ticks, rejection of a second Task Manager or Launcher launch and reacquisition after it exits, Files listing the root, entering `/bin` and returning with Back, and simultaneous launch of 200 clients, exceeding the old 192 surface-slot layout limit, together with Task Manager. Desktop display is judged by GOP readback, and state after exit by the physical frame count including shared pages. If input is missing, check `qmp.log` and `serial.log` in the same VM directory.
4. A dedicated VM first causes a #PF (error 5) by reading the kernel region from Ring 3. After reclaiming only that process and continuing through the input test, it writes to RX code from the supervisor. Only in this VM are `[ERROR] user exception 14` and `[ERROR] page fault` expected. It succeeds only if vector 14, error 3, CR2, and RIP all match. Each VM requires both its dedicated PASS line and the isa-debug-exit exit code 33.

If it does not boot, check serial.log. If it stays on the UEFI logo, check the non-Secure-Boot pair and the boot path. For an ELF error, relink with a normal os-build. For a kernel panic or exception, check the phase and RIP, and for a page fault, CR2 and the permissions. On a slow environment, watch the progress and extend the timeout. There is no need to stop another running QEMU.