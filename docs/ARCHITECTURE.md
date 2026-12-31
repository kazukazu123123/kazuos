# Current kernel foundation

The target is x86-64 UEFI, a single BSP, Rust nightly / no_std. There is no binary compatibility layer for the old OS. The following describes the current implementation. The boot ABI and the prototype system call ABI are independent.

## Boot sequence

```text
UEFI → BOOTX64.EFI → verified ELF, initramfs, GOP, RSDP, dedicated stack
  → ExitBootServices → provisional CR3 → SysV _start
  → COM1 → BootInfo verification → GOP → CPU / GDT / TSS / IDT
  → physical pages → own CR3 → heap → ACPI
  → PIC mask / I/O APIC / LAPIC → calibration → STI → IRQ check
  → threads and synchronization → Ring 3 startup, IPC, reclamation → PS/2 → Ring 3 compositor (apps start on demand)
  → first frame → event wait (HLT when idle)
```

CPU-specific instructions, exception entry, and page tables live in `arch/x86_64`. Firmware-derived information, COM1, the APICs, and hardware timers live in `hal`. Interrupt allocation, monotonic time, memory management policy, and debug display are handled by `interrupt`, `time`, `memory`, and `debug` respectively.

## Boot contract

1. The loader reads KERNEL.ELF from the filesystem it booted from. Only ELF64 little endian, x86-64, static ET_EXEC is accepted. PT_LOAD segments number at most 8, are 4 KiB aligned, and total at most 64 MiB. File ranges, alignment, page-granularity overlap, R / RX / RW permissions, and an entry point inside an executable file region are verified. Dynamic loading and W+X are rejected. Contiguous physical pages are zeroed before segments are copied, and BSS is left zeroed.
2. `kazuos_boot_protocol::BootInfo` is a repr(C) struct of fixed-width integers. The magic is KAZUOS64, the version is 3, and size is the byte count of the whole struct. clock passes the UEFI time as seconds since midnight, or u64::MAX if it cannot be obtained. A Range is the half-open interval of a physical start and a byte length. A Segment offset is the difference from both the kernel physical start and the link base. Region information holds up to 2048 final UEFI descriptors inline, with physical range, type, and attributes. Initialization does not continue with an empty map or one over the limit.
3. BootInfo itself, the kernel, the 256 KiB stack, the provisional page tables, and INITRD.CPIO are allocated as LoaderData, and ownership passes to the kernel. These and the GOP range are treated as reserved. BootInfo is kept read-only for the lifetime of the kernel. GOP and ACPI are borrowed device and firmware regions and are not freed. RSDP prefers ACPI 2. After dependencies on files, protocols, and the pool are removed, the uefi crate handles fetching the final map and retrying ExitBootServices. Boot Services are not used after that.
4. Four-level firmware paging with a lower identity map, CPL0, long mode, and NX support are assumed. The lower half of the provisional PML4 is inherited for the transition, and the ELF is placed in the upper half. IF=0, DF=0, CR0.WP=1, EFER.NXE=1, CR4.PGE=0. The calling convention switches from UEFI to x86-64 System V. RDI is a valid, aligned BootInfo pointer, and readability of the whole struct is the loader's responsibility. RSP is set to a 16-byte boundary at the end of the stack and a call is made, so RSP mod 16 = 8 at entry. Returning is prohibited. No other register values are relied on.

## Memory

| Region | Purpose and permissions |
| --- | --- |
| Low sparse direct map | Equal to the physical address. Normal RAM and the stack are RW+NX; BootInfo, the initramfs, and ACPI are RO+NX. Aligned parts also use 2 MiB pages. Page 0 is unmapped |
| GOP, LAPIC, I/O APIC | Individual identity maps, RW+NX, UC via PWT+PCD. If PAT is present, entry 0=WB and 3=UC are requested |
| `0xffff_a000_0000_0000` | Fixed 2 MiB heap, RW+NX. Uses linked_list_allocator's LockedHeap and alloc |
| `0x0000_4000_0000_0000` | Each ELF and stack in the first 2 MiB of the 512 GiB user branch. Configurations using the same PML4 slot as the kernel direct map are rejected. Page directories for higher regions are created on demand |
| `0x0000_4000_0020_0000` | Shared surface region, 256 GiB of address space. Each surface is allocated dynamically at a 2 MiB stride, first-fit over the compositor's live grants, and its address is reused after the window closes. Only permitted pages are mapped, so physical memory runs out long before the layout does |
| `0x0000_4040_0000_0000` | Dynamic heap region, 1 GiB of address space above the surface region. MEM_ALLOC maps zeroed private RW+NX pages here, MEM_FREE unmaps one exact allocation, and exit reclaims the rest |
| `0x0000_4040_8000_0000` | GOP alias used only by the compositor, UC / RW / NX |
| `0x0000_4040_c000_0000` | Compositor-only wallpaper and compositing RAM. Window snapshots are private allocations in the compositor heap, sized to each app |
| `0xffff_b000_0000_0000` | 64 KiB kernel stacks, each with a 4 KiB unmapped guard at the bottom of its slot |
| `0xffff_c000_0000_0000` | Temporary 4 KiB for map inspection. Unmapped after inspection |
| `0xffff_ffff_8000_0000` | Higher Half link base. Text RX, rodata RO+NX, data / BSS RW+NX. The kernel's own CR3 has no low alias of the kernel |

Physical pages are taken only from writable WB ConventionalMemory of at least 1 MiB. Runtime, MMIO, ACPI, Loader, Boot Services, and reserved regions are not reused. The management table is one byte per frame up to the maximum target physical page; it is allocated in contiguous RAM and excluded. Freeable allocations are distinguished from fixed pages, and out-of-range, unaligned, reserved, and double frees are rejected. The used statistic is the amount allocated from this pool and does not include firmware reservations.

Its own four-level tables are built, translations for the stack, BootInfo, GOP, and so on are verified, and CR3 is updated. Page changes after the switch invalidate the local TLB. The kernel tables and kernel heap backing are fixed pages; empty intermediate tables are not reclaimed, the kernel heap does not grow, and other CPUs' TLBs are not invalidated. Dynamic user heap mappings invalidate the local TLB entry for each page they map or unmap.

## Exceptions, interrupts, and time

- The GDT, TSS, a 256-vector IDT, and a 32 KiB IST for double faults are permanently installed. The assembly entry normalizes the presence or absence of an error code and saves the general-purpose registers and CPU frame. A fatal exception prints the registers, stage, and error, then halts. #PF also prints CR2 and the access type. A Rust panic prints the location and the RIP / RSP / RFLAGS obtained inside the diagnostic function. This differs from the saved frame at exception time.
- COM1 limits its polling count and cuts off output if there is no response. INFO / ERROR and boot information are also drawn on the verified 32-bit RGB/BGR GOP. Stride is in pixels. The initial console is not a GUI. Diagnostics are limited for faults that occur before GOP verification or before its own IDT is set up.
- The RSDP in ACPI reclaim / NVS, the XSDT or RSDT, and the lengths and checksums of referenced tables are verified. The MADT provides the CPU count, LAPIC address and override, I/O APICs and GSI bases, and the PC/AT compatibility flag. The MSR and LAPIC base are checked for agreement. Both compatible PICs are masked, and all I/O APIC external inputs are initially masked. At PS/2 initialization, the MADT ISA interrupt overrides (GSI, polarity, trigger mode) are applied and IRQ 1 and 12 are delivered to the BSP.
- Dynamic registration uses vectors 48 to 254 except 0x80. Vector 255 is for spurious interrupts and needs no EOI. The LAPIC timer is calibrated by measuring the FADT I/O PM timer (the ACPI-specified 3,579,545 Hz) for about 20 ms. The current period is 100 Hz, and the count is computed per environment. On each IRQ, the PM counter difference, accounting for wrap, is converted to ns to advance monotonic time, and an EOI is issued. After initial progress is confirmed with a deadline, normal boot HLTs with interrupts enabled.

## Threads and synchronization

`scheduler.rs` is a BSP-only round robin. Only the two boot and idle slots are reserved; init, desktop, and client threads are added as needed (bounded by physical memory and the kernel stack region). On interrupt return, the next runnable task is chosen. Timer preemption and voluntary switching via the kernel's `int 0x20` use the same path. A normal IRQ switches after EOI. If there is no runnable normal task, the idle thread HLTs.

The CPU frame, general-purpose registers, and FXSAVE64 area are kept on each kernel stack, and the selected frame is resumed with FXRSTOR64 and IRETQ. x87 / SSE are supported; AVX and TLS are not. Sleep returns at a monotonic-time deadline. A finished thread is not reused until join receives its exit value; after reclamation, the fixed stack is reused.

`bsp::Cell` disables IRQs briefly to protect internal state. It is not borrowed across a schedule. A Mutex consists of a single-permit semaphore and an RAII guard. Waiting keeps interrupts disabled from checking the permit count until park; signal increments the permit count and wakes one waiter. Waiting inside an IRQ is not allowed. Fairness and priority inheritance are not guaranteed.

## User space and IPC

The loader reserves INITRD.CPIO of at most 16 MiB and passes its start and actual file length in BootInfo. The kernel uses `kazuos_image_format` to verify the uncompressed CPIO newc length, terminator, duplicates, and execute permission, and extracts `bin/init`, `bin/desktop`, `bin/notes`, `bin/calculator`, `bin/paint`, `bin/taskmgr`, and `bin/files`. ELF verification is shared with the loader. The range from end of file to BSS is zeroed, per-segment W^X is applied, and a 64 KiB RW+NX user stack with a lower guard is provided.

One process has one thread. It owns its own CR3, dedicated four-level tables, and pages; kernel mappings are shared supervisor-only. Switching sets CR3 and TSS.RSP0. The Ring 3 entry has CS=0x33, SS=0x2b, RSP mod 16 = 8, RDI=PID. A normal user exception abnormally terminates that thread, and user-owned pages are freed after join. If the result of the required init pair at boot is invalid, the boot check fails.

The canonical prototype ABI is `crates/abi`. Via DPL 3 `int 0x80`, RAX is the number, RDI/RSI/RDX are arguments, and RAX is the result with payload in RDX/RCX. Only the FILE_OPEN path (at most 256 bytes) and the LOG_WRITE text (at most 512 bytes) are copied in from user memory, and FILE_READ / DIR_READ copy out to a validated writable user range. At each page boundary, present / user (and writable, for copies out) is checked at every level of the current CR3, and the data moves through the direct map. User pointers are not retained.

The user heap starts in a static 64 KiB BSS arena and grows through MEM_ALLOC in 256 KiB chunks (larger allocations request exactly the pages they need). Grown regions stay mapped for reuse until exit, when the kernel reclaims every dynamic heap page of the process, freed or not. The GET_PROCESS_INFO memory figure includes dynamic heap pages.

| Number | Description |
| --- | --- |
| 0 EXIT | Uses RDI as the exit value and does not return |
| 1 YIELD | Yields to the next runnable thread |
| 2 GET_PID / 3 MONOTONIC_NS | Returns its own PID / monotonic time |
| 4 IPC_SEND | Sends the 64-bit value in RSI to the destination in RDI. The kernel attaches the source PID |
| 5 IPC_RECEIVE | Takes the head entry; RDX=source, RCX=value |
| 6 SURFACE_INFO | RDI=window ID, or 0 for the caller's own writable surface. RDX=surface address, RCX=byte count shifted left by one, plus writability in the low bit. Ungranted returns DENIED |
| 7 FILE_OPEN | RDI=path start, RSI=length. Opens a read-only initramfs file, a directory, or a /dev/input device (compositor only, else DENIED). On success RAX=fd (3 to 18, at most 16 per process); an invalid path or range returns INVALID, an unknown path NOT_FOUND, a full table TOO_MANY_FILES. Numbers 7 to 9 were DEVICE_OPEN/READ/CLOSE before /dev was unified into the file namespace and are reused, not left as holes |
| 8 FILE_READ | RDI=fd, RSI=buffer, RDX=length. Copies file bytes and returns the count (0 at EOF, at most 64 KiB per call); a directory returns IS_DIRECTORY. A device returns one 8-byte input record (kind 1 = key: code u16 LE, down flag; kind 2 = mouse: dx, dy i16 LE, buttons), or AGAIN when empty. A closed fd returns BAD_FD |
| 9 FILE_CLOSE | RDI=fd. Closes the handle; a closed fd returns BAD_FD. All fds are closed when the process exits |
| 10 DIR_READ | RDI=fd, RSI=name buffer, RDX=buffer length. Writes one entry name per call and returns its length, with the kind in RDX (0 file, 1 directory, 2 device) and the file size in RCX; 0 at the end. A non-directory returns NOT_DIRECTORY |
| 11 FILE_INFO | RDI=fd. Returns 0 with the kind in RDX and the file size in RCX |
| 12 WAIT_EVENT | RDI=upper limit in ns. Returns on unread IPC, input (compositor only), or the deadline |
| 13 INPUT_NEXT_FD | Compositor only. The fd corresponding to the queue head. AGAIN if empty |
| 14 DISPLAY_MODE / 15 DISPLAY_PRESENT | Gets GOP dimensions, stride, and format / notifies that the first frame is complete. Screen transfer itself is Ring 3 |
| 16 BOOT_CLOCK | The firmware clock at boot. The taskbar uptime uses MONOTONIC_NS |
| 17 APP_LAUNCH | Desktop only. RDI=window ID (nonzero, desktop-chosen, never reused), RSI=app number. Returns the new PID; a zero or busy ID returns INVALID, a duplicate Task Manager ALREADY_RUNNING, exhausted frames or kernel heap OUT_OF_MEMORY, and other inability to start AGAIN. The launcher shows Out of memory for OUT_OF_MEMORY |
| 18 APP_TERMINATE | Desktop only. RDI=window ID, RSI=target PID. Reclaims the process matching both and returns 0; a mismatch returns NO_PROCESS |
| 19 GET_PROCESS_INFO | Desktop / taskmgr only. RDI=enumeration index (live processes counted in start order; past the end returns NO_PROCESS). RAX=PID, RDX low 32 bits are memory bytes and high 32 bits are the image number (0 to 4 are apps, 5 is desktop, 6 is init, 7 is idle), RCX=CPU ticks |
| 20 START_SESSION | PID 1 only. Requests that the desktop start and waits until the session ends |
| 21 LOG_WRITE | RDI=text start, RSI=length (at most 512 bytes, UTF-8). Writes `pid=<pid> <text>` to the serial log. An invalid range or encoding returns INVALID |
| 22 MEM_ALLOC | RDI=page count. Maps that many zeroed private RW+NX pages in the heap region and returns the first address. A zero or over-region count returns INVALID, exhausted address space or frames OUT_OF_MEMORY |
| 23 MEM_FREE | RDI=address, RSI=page count. Unmaps one exact MEM_ALLOC range of the caller and returns 0. Anything else returns INVALID and changes nothing |
| 24 SURFACE_RESIZE | Desktop only. RDI=window ID, RSI=client width in the low 32 bits and height in the high 32 bits (at most 4096 by 4096, a kernel sanity cap; the compositor clamps windows to the screen). Grows the window surface at its existing address to back that size and returns 0; the surface never shrinks. An out-of-range size returns INVALID, an unknown window NO_PROCESS, and exhausted frames OUT_OF_MEMORY |
| 25 MEMORY_INFO | Desktop / taskmgr only. Returns used physical frame bytes in RAX, free frame bytes in RDX and their sum, the usable RAM total, in RCX |

Sending and receiving each use a 16-entry FIFO; success is 0, empty or full is AGAIN, an invalid destination is NO_PROCESS, and an undefined number is UNKNOWN. At boot, two instances of the same Rust ELF (fixed PID 1 and 2) verify independent BSS and an IPC round trip 42 → 43. The boot exchange also uses a one-page shared region and verifies that access to an unpermitted grant and to raw input is denied. After verification, PID 2 and the shared page are reclaimed, and PID 1 waits for the session to end with START_SESSION. PID 0 is the actual idle thread and cannot be an IPC destination.

## Input

Following the FADT 8042 information, PS/2 translated scancodes (set 1, E0 as bit 8) and 3-byte mouse packets are decoded. Inside the interrupt, at most 32 bytes are processed and queued in a 128-entry kernel queue. If it is full, new events are dropped and counted. Input contents are not logged to serial. On a configuration where initialization fails, a warning is printed and boot continues without input. Pause, mouse wheel, and USB HID are not supported.

The initramfs is mounted read-only at the root: `/bin/init` and the other app ELFs are regular files, directories are implied by path prefixes, and `/dev` and `/dev/input` are virtual directories in the same namespace. Paths must be absolute and at most 256 bytes; duplicate and trailing slashes and `.` components are dropped, `..` pops one component, and popping past the root returns INVALID. There is no write path. `/dev/input/mouse` and `/dev/input/keyboard` open only for PID 10, the compositor, which the kernel starts at a fixed PID; other processes get DENIED. Each FILE_READ on a device consumes one event of that kind as an 8-byte record and returns AGAIN if empty. There is a single queue, read in arrival order via INPUT_NEXT_FD. DISPLAY_MODE / DISPLAY_PRESENT are likewise compositor-only. PIDs are not dynamically reused.

## Desktop and shared memory

```text
PS/2 IRQ → kernel input queue → /dev/input/mouse, keyboard
                              ↓
             bin/desktop (PID 10) → GOP
           events ↓   ↑ COMMIT + shared pixels
         bin/notes | bin/calculator | bin/paint | bin/taskmgr | bin/files
                   (PIDs assigned from 11 per request)
```

- The compositor and each client are Ring 3 processes with separate CR3s. Surfaces are granted before startup at dynamically allocated addresses, sized to the app's initial client size and zeroed. SURFACE_RESIZE grows a surface in place, up to the screen size (the kernel caps a single surface at 4096 by 4096 as a sanity bound), when its window is resized; grown pages are zeroed and the surface never shrinks before the window closes. For the same physical frames, the app has RW+NX, the compositor RO+NX, and other apps no mapping. The owner is reference-counted on the BSP and retained until the last address space is freed after join.
- A client receives a command, draws, and replies COMMIT. The compositor copies the image at the size the client was told to draw at into private RAM before issuing the next request. There is one in-flight request per window and a 64-entry wait queue. Mouse moves are coalesced, and new arrivals are dropped when full.
- The appearance and launcher behavior are ported from `userspace/programs/gui.rs` and `userspace/runtime/gui_ui.rs` in `kazuos-legacy` (3741e67). The old KXE and old GUI protocol are not used; individual ELFs are loaded from the launcher. The launcher itself is a movable window inside the compositor. Display occurs only when the press and release positions are inside the same button.
- The taskbar arranges buttons in the order windows were opened and manages stacking order and focus independently. Three passes of radius 8 px horizontal and vertical box blur are applied to the 40 px band. For the per-second uptime update, only the area behind the text is saved and reused.
- `crates/gui` provides software drawing, glyphs, buttons, and event formats. `apps/desktop` composites the grid-pattern wallpaper, windows, taskbar, and cursor. A scene change recomposites and presents only the dirty region (for a drag, the old and new window bounds), expanding to the whole taskbar strip when the change touches it because the glass blur reads the strip; a cursor move alone restores the old position and draws at the new one. Unlike the driver, US keyboard layout interpretation is done on the app side.
- The canonical app list is `crates/abi/src/apps.rs`. Numbers are 0 to 4 in Notes / Calculator / Paint / Task Manager / Files order, separate from PIDs. Each window has an independent PID, CR3, shared surface, and IPC queue. There is no fixed limit on the number of windows; a surface address is allocated when one opens and reused when it closes, and window IDs count upward without reuse. How many can be open at once is determined by physical memory (the shared surface at its current size plus the compositor snapshot and private pages). The selftest opens 200 client windows plus Task Manager at once. Task Manager is single-instance per app; at startup it try_locks a kernel Mutex and holds the guard until the process is reclaimed. Selecting it again brings the existing window to the front. Arbitrary paths cannot be executed. Files launches a catalog binary from /bin by sending LAUNCH_REQUEST with the app index to the compositor, which validates the sender and index, launches it, and answers LAUNCH_RESULT with the result code, so APP_LAUNCH stays desktop-only. In Files a single click selects, double click or Enter opens, and right click opens a context menu (Open or Launch, Info, Refresh, Back). Pointer events carry button levels and repeat while a button is held during a drag; clicks act on the press edge only, so holding and moving is one press, not a stream of clicks. A right press raises the window and captures the pointer inside its client area without starting a move or resize drag. Surface pixels are ARGB8888: the gui drawing helpers write opaque alpha, an unwritten pixel stays zero and composites as fully transparent, and the compositor alpha-blends the snapshot over the scene. Only a fully opaque window occludes windows below it. A client may request backdrop blur with the SET_BLUR compositor message (runtime `set_backdrop_blur`), and the compositor then blurs the composed backdrop under the transparent parts of its surface; the default is off. A client may also set its window style with SET_STYLE (runtime `set_window_style`): borderless, titlebar on or off, movable, and resizable. The default is framed with a titlebar, movable, and resizable. Resizing drags edges and corners with matching resize cursors and clamps the client size per dimension between the minimum (160 by 100) and the screen (height leaves room for the taskbar); the kernel grows the surface to fit and PAINT carries the new size to the client. The previous frame stays on screen at its own size until a frame drawn at the new size commits, so a reply drawn before the resize is never read with the new stride. If the staging snapshot for the new size cannot be allocated, the window keeps its old bounds and size instead of aborting the compositor. A non-movable window ignores frame drags, and a borderless window has no frame to drag.
- The boot task holds physical page management and process ownership. Desktop passes start and end requests and waits for the response, so desktop's CR3 is inactive while shared pages are added or removed. Reloading CR3 on resume discards stale translations. BSP only.
- Minimizing keeps execution going. On close, STOP is sent, and even if there is no response the target is stopped with APP_TERMINATE. The read-side shared mapping is removed, the client is joined, and its dedicated and shared frames are freed. Surface page tables stay mapped in the compositor for address reuse, and the snapshot allocation returns to the compositor heap. After a restart, messages from the old PID are discarded. Desktop detects abnormal termination about once a second and reclaims it.
- Task Manager is permitted by the kernel-assigned image number. The memory column shows the private pages at startup (including page tables) and the app's shared drawing surface in KiB, excluding GOP. Idle shows the size of its dedicated kernel stack. End task sends the target PID to desktop over IPC, which verifies the sender and target before terminating it. Idle, init, and desktop are excluded; Task Manager may end itself, which closes it through the same STOP and reclaim path. The CPU % column divides each process tick increase over the 500 ms sampling window by the elapsed wall time in ticks, so idle time counts in the denominator; a process shows - until it has been sampled twice. The Performance tab shows total CPU use (100 percent minus idle) and physical frame use from MEMORY_INFO, each with a 30 second history graph sampled on the same 500 ms timer. Only the flagged timer PAINT refreshes Task Manager data; launch, close, raise, input, and resize PAINTs redraw the existing data at the current size.
- CPU ticks are not a count of 100 Hz interrupts but elapsed ACPI PM timer counts (3,579,545 Hz). The scheduler adds the difference on interrupt return, on WAIT_EVENT and YIELD, or when the current task's statistics are queried. It is an approximation including interrupt and system call processing time, and idle includes HLT time. 24 / 32-bit wrap is corrected on the assumption that the periodic interrupt interval is shorter than one counter wrap.
- A minimum 640x480, 4 KiB aligned, 32-bit GOP is required. The visible region is rounded to pages and checked to be within the GOP range and at most 64 MiB. The display is the same `up H:MM:SS` as the old version.

## Current limitations

Real hardware is unverified. Secure Boot signing, five-level paging, x2APIC mode, GOP BltOnly / BitMask, and machines without a PM timer are not supported. Each ACPI table must be at most 1 MiB and lie within a single corresponding memory descriptor. Monotonic time is not a wall clock and is updated at IRQ granularity; if the PM timer wraps multiple times during a long interrupt stop, the elapsed time cannot be recovered. The exception paths confirmed in tests are not exhaustive verification of all exceptions.
