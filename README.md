# KazuOS

A desktop OS for x86-64 and UEFI, written in Rust nightly. **Five GUI apps can be launched individually from the Ring 3 desktop.** There is no fixed limit on the number of windows; how many can be open at once is bounded by physical memory. Memory management and interrupt handling live in a custom, mostly monolithic kernel, while compositing, window management, and input dispatch run in user space. Binary compatibility with the old [KazuOS](https://github.com/kazukazu123123/kazuos-legacy) ABI or with other operating systems is not a goal.

## Running

Install rustup, a linker for host Rust, QEMU for x86-64, and matching non-Secure-Boot OVMF CODE / VARS files, then run the following from the repository root.

```sh
cargo os-build
cargo os-run
```

Boot is complete when the initialization log gives way to the grid-pattern wallpaper and the taskbar. Click KazuOS on the taskbar to open the launcher. **KazuOS READY** is printed to the serial console after the first frame is drawn. To check boot without a display, use `cargo os-run --smoke`. Close the QEMU window to exit.

### Using the desktop

| Action | Result |
| --- | --- |
| KazuOS on the taskbar | Open the launcher, or close it if it is already open |
| Left Windows key | Open the launcher, or bring it to the front |
| F1 / F2 / F3 | Open Notes / Calculator / Paint, each as a new process |
| F4 / Ctrl + Shift + Esc | Open Task Manager, or restore and raise it if it is already running |
| Drag a title bar | Move the window. The titlebar buttons minimize, maximize or restore, and close (red x) |
| App name on the taskbar | Minimize if it is in front, otherwise show or restore it |
| Alt + Tab / Alt + F4 | Switch between visible apps / close the current app. Use the mouse if the host captures these keys |
| ^ / v on the taskbar (narrow screens only) | Switch to the previous / next page |

The `kazuos-legacy` desktop, ported to the current Ring 3 environment. The launcher is its own process, split out of the compositor; the taskbar stays in the desktop. Click an app name in the launcher, or select it with the arrow keys and press Enter, to open it. The `up` value at the right end of the taskbar is the time since boot.

Notes supports appending ASCII text, newlines, and deleting from the end on a US keyboard layout (up to 1024 bytes). Calculator does integer arithmetic. In Paint, pick a color and draw by dragging with the left button. **There is no save feature.** Minimizing keeps the PID and contents; closing sends STOP and ends the process, force-terminating it after a 5 second grace period if it does not exit itself. The window stays visible, with a dimmed titlebar, during the grace period. Relaunching starts with a new PID and initial state.

Task Manager updates PID, memory (KiB), CPU %, CPU ticks, and name every 0.5 seconds on a timer, never on input events. CPU ticks are execution time accumulated by the scheduler (3,579,545 ticks per second), and do not increase while a process is not running, such as when it is waiting for input. CPU % is the tick increase over the last sampling window divided by the elapsed wall time, shown as - until a process has been sampled twice. Select a row and press **End task** to terminate that app, including any unsaved contents. `idle` (PID 0), `init` (PID 1), and `desktop` (PID 10) cannot be ended with this button. Task Manager itself can, which closes it.

Files is a read-only file manager over the initramfs at the root, with `/dev` as a virtual tree. Open it from the launcher. A single click selects an entry and shows its kind and size, with a short text preview when the file looks like text. Double click or Enter opens it: a directory is entered and a catalog `.kxe` binary in `/bin` is launched through the desktop. Right click opens a context menu with Open or Launch, Info, Refresh, and Back. Arrow keys move the selection.

Kernel Log Viewer tails `/dev/klog`, the kernel log ring buffer, refreshing every 0.5 seconds. It follows new lines by default; scroll with the arrow keys, Page Up/Down, Home/End, or the scrollbar, and toggle following with the Follow button or F. Clear empties the view only. App log output goes to the serial console and never appears here.

Device files live under `/dev` in the same namespace: `/dev/input/mouse` and `keyboard` for the compositor, and the writable `/dev/null` and `/dev/zero`. Regular files are read-only; FILE_WRITE and FILE_IOCTL act on device fds. Ring 3 driver modules (KDM) claim ports, IRQs, and MMIO ranges from the kernel exclusively and register device nodes under /dev; file operations on a node forward to the driver as queued requests. Only a process loaded as a driver from a .kdm file through KDM_LOAD may claim or register (KDM_UNLOAD stops it and unregisters its nodes); APP_LAUNCH cannot start a driver. The RTC driver (`/drv/rtc.kdm`) publishes /dev/rtc (read an HH:MM:SS line, or ioctl for seconds and date), and PS/2 stays in the kernel.

Each of `apps/{init,desktop,notes,calculator,paint,taskmgr,files,klogviewer,launcher}` and the driver `drivers/rtc` is a separate Cargo package and ELF. `init` requests that the desktop be started and stays resident until the session ends. `idle` is a kernel thread that waits when no other thread is runnable.

Notes, Calculator, Paint, Files, and Kernel Log Viewer can each be opened multiple times, with no fixed limit on the total number of windows. When the same app is open more than once, `#PID` is appended to its title and taskbar entry. Click the taskbar to return to an existing window. Task Manager and the Launcher are each limited to a single instance.

```sh
cargo os-test
cargo os-image --release
cargo os-iso --release
```

These verify boot, scheduling, process isolation, IPC, shared buffers, automated PS/2 input, and GUI operation in two configurations, and check Ring 3 and kernel protection violations in a separate VM. The distributable boot images are `target/os/release/kazuos.img` and the UEFI-bootable `target/os/release/kazuos.iso`. It is not an installer for real hardware.

## Reading order

1. [Development environment, commands, and troubleshooting](docs/BUILDING.md)
2. [Implemented structure, boot ABI, and constraints](docs/ARCHITECTURE.md)
3. [Future plans](docs/ROADMAP.md)
4. [Rules for making changes](AGENTS.md)
