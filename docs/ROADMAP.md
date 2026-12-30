# Future plans

Everything from here on is **not implemented**. For the current state, see the [kernel foundation](ARCHITECTURE.md). Starting from the current minimal ABI and IPC, the detailed permission model and driver boundaries will be decided when they are extended.

## 1. Kernel extensions

Consider multiple threads within a process, generation management when PIDs are exhausted, signals and exit monitoring, dynamic creation, permission delegation and removal of shared regions, and IPC with permissions. Replace the BSP-only locking, set up per-CPU state and inter-CPU TLB invalidation, and move to SMP. Also consider making the timer tickless.

## 2. Storage and devices

Set up PCI / PCIe enumeration, device and driver management, and generic IRQ delivery. Add, in stages, a generic VFS and device tree, storage drivers, USB, HID, enumeration and hotplug of multiple input devices, networking, and audio. Each driver's execution space will be decided by comparing its purpose, performance, fault isolation, and safety.

## 3. User space

Provide ELF loading from outside the initramfs, an expanded user-space runtime, system services, and application management. Make the CLI and terminal independent apps, usable for headless operation and debugging as well.

## 4. Desktop

Expand from the 4 registered apps to dynamic app registration and multiple windows in one process. Consider resizable windows, incremental redraw updates, recovery from client failure, a Japanese font and IME, persistent storage, a file manager, a settings app, and GPU acceleration.

Keep the GUI as the standard startup and do not assume a CLI. Also consider separately a headless boot mode that does not require a GUI process. Keep the initialization kernel console and the desktop independent.
