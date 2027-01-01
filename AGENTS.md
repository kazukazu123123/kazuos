# KazuOS Development Rules

## Scope and Boundaries

- x86-64, UEFI, Rust nightly, edition 2024, no_std. BSP only. Do not add Legacy BIOS, other CPUs, or compatibility layers.
- Place CPU instructions, registers, exception entry points, and page table formats in `crates/kernel/src/arch/x86_64/`, device and firmware handling in `hal/`, and policy and resource management on the kernel side. Do not create empty modules for future use or unnecessary traits.
- The canonical source for the boot ABI is `crates/boot_protocol`. Represent it with fixed-width integers and repr(C), and when breaking compatibility, update the version, validation at both ends, design documents, and tests at the same time. The canonical source for the system call ABI is `crates/abi`. Validate the user side (`apps/`, `drivers/`, and `crates/runtime`) and the kernel side (`syscall`) at the same time. Unify shared library crate names with the `kazuos_` prefix, and use the app name for executables.
- The compositor and apps run in Ring 3. Keep them separate from the kernel's early console. Allow input devices and GOP only to the compositor, and make drawing buffers writable only by clients. Return a shared frame only after reclaiming its last mapping owner. Do not describe unimplemented designs as current specifications.

## Implementation

- Split code into small files and same-named directories, and do not use mod.rs. Comments are in English, and line endings are LF. Before adding a dependency, check the stable version and its features, and specify only the features needed, with a full version number.
- For unsafe code, explicitly state the necessary preconditions, such as ownership, lifetime, alignment, execution permissions, and interrupt state. Validate addition, multiplication, lengths, and overlaps in external input before creating references.
- Resolve dependencies on Boot Services before ExitBootServices. Do not reuse reserved pages. Map code as RX, data as NX, and devices with appropriate cache attributes.
- During interrupts, exceptions, and panics, do not depend on the heap, locks that keep waiting, or firmware. Set an upper bound on device waits, and include the initialization stage in diagnostics.
- Do not block or schedule while borrowing `bsp::Cell`. Make the wait condition and park indivisible within an IRQ-disabled section. The user CR3 shares all kernel stacks with supervisor permissions, and do not free pages before join.
- QEMU-specific exit is for test builds only. Do not write to the original firmware, and do not operate on anything other than child processes that were started. Place generated artifacts under target.

## Verification

Divide changes into small steps, and at each step verify the build and boot for the target. `cargo check --workspace` alone does not verify linking or booting.

```sh
cargo fmt --all -- --check
rustfmt --edition 2024 --check scripts/os.rs
cargo test --workspace
cargo os-build
cargo os-run --smoke
cargo os-test
```

After changes to the ABI, linker, memory, exceptions, timers, scheduler, or user space, also verify with a release build. Isolate abnormal cases in a dedicated VM, and check the logs and exit codes against each other. Update related documents at the same time, and report the configurations that were run separately from the scope that remains unverified.
