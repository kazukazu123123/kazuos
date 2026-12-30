#![no_std]
#![no_main]
mod paging;
use kazuos_boot_protocol::*;
use kazuos_image_format::elf::Image;
use uefi::{
    boot::{self, AllocateType, MemoryType},
    fs::FileSystem,
    mem::memory_map::MemoryMap,
    prelude::*,
    proto::console::gop::{GraphicsOutput, PixelFormat},
    table::cfg::ConfigTableEntry,
};

fn allocate(size: u64) -> Range {
    let bytes = size.next_multiple_of(PAGE);
    let page = boot::allocate_pages(
        AllocateType::AnyPages,
        MemoryType::LOADER_DATA,
        (bytes / PAGE) as usize,
    )
    .expect("UEFI AllocatePages failed");
    // The allocation is unique, identity mapped and retained across ExitBootServices.
    unsafe { page.as_ptr().write_bytes(0, bytes as usize) }
    Range {
        start: page.as_ptr() as u64,
        bytes,
    }
}

fn framebuffer() -> Framebuffer {
    let handle = boot::get_handle_for_protocol::<GraphicsOutput>().expect("GOP missing");
    let mut gop = boot::open_protocol_exclusive::<GraphicsOutput>(handle).expect("GOP busy");
    let mode = gop.current_mode_info();
    let (w, h) = mode.resolution();
    let format = match mode.pixel_format() {
        PixelFormat::Rgb => RGB,
        PixelFormat::Bgr => BGR,
        _ => panic!("GOP requires linear RGB/BGR"),
    };
    let mut fb = gop.frame_buffer();
    Framebuffer {
        memory: Range {
            start: fb.as_mut_ptr() as u64,
            bytes: fb.size() as u64,
        },
        width: w as u32,
        height: h as u32,
        stride: mode.stride() as u32,
        format,
    }
}

#[entry]
fn main() -> Status {
    uefi::helpers::init().expect("UEFI init failed");
    boot::set_watchdog_timer(0, 0x10000, None).expect("watchdog disable failed");
    assert!(paging::supported(), "four-level paging and NX required");
    let data = FileSystem::new(
        boot::get_image_file_system(boot::image_handle()).expect("boot disk missing"),
    )
    .read(cstr16!("\\KERNEL.ELF"))
    .expect("cannot read KERNEL.ELF");
    let image = Image::parse(&data).expect("invalid x86-64 kernel ELF");
    let info_pages = allocate(size_of::<BootInfo>() as u64);
    // All fields are integer types. The fresh zeroed pages are aligned and large enough.
    let info = unsafe { &mut *(info_pages.start as *mut BootInfo) };
    info.magic = MAGIC;
    info.version = ABI;
    info.size = size_of::<BootInfo>() as u32;
    info.kernel = allocate(image.bytes);
    // This is the only mutable view of the validated image allocation.
    image.load(&data, unsafe {
        core::slice::from_raw_parts_mut(info.kernel.start as *mut u8, image.bytes as usize)
    });
    drop(data);
    let archive = FileSystem::new(
        boot::get_image_file_system(boot::image_handle()).expect("boot disk missing"),
    )
    .read(cstr16!("\\INITRD.CPIO"))
    .expect("cannot read INITRD.CPIO");
    assert!(
        (1..=16 * 1024 * 1024).contains(&archive.len()),
        "invalid initramfs size"
    );
    let dest = allocate(archive.len() as u64);
    // Fresh LoaderData reservation, kept immutable through the handoff.
    unsafe {
        core::ptr::copy_nonoverlapping(archive.as_ptr(), dest.start as *mut u8, archive.len())
    }
    info.initramfs = Range {
        start: dest.start,
        bytes: archive.len() as u64,
    };
    drop(archive);
    info.segments = image.segments;
    info.segment_count = image.count as u32;
    info.stack = allocate(256 * 1024);
    info.tables = allocate((3 + image.bytes.div_ceil(512 * PAGE)) * PAGE);
    info.framebuffer = framebuffer();
    info.clock = match uefi::runtime::get_time() {
        Ok(t) if t.hour() < 24 && t.minute() < 60 && t.second() < 60 => {
            u64::from(t.hour()) * 3600 + u64::from(t.minute()) * 60 + u64::from(t.second())
        }
        _ => u64::MAX,
    };
    info.rsdp = system::with_config_table(|entries| {
        [ConfigTableEntry::ACPI2_GUID, ConfigTableEntry::ACPI_GUID]
            .into_iter()
            .find_map(|id| {
                entries
                    .iter()
                    .find(|e| e.guid == id)
                    .map(|e| e.address as u64)
            })
    })
    .expect("ACPI RSDP missing");
    uefi::println!(
        "KazuOS UEFI: ELF loaded at {:#x}, entry {:#x}, exiting boot services",
        info.kernel.start,
        image.entry
    );
    // No protocol handles, pool allocations to free, or console calls remain.
    let map = unsafe { boot::exit_boot_services(None) };
    if map.len() <= MAX_REGIONS {
        for (out, d) in info.regions.iter_mut().zip(map.entries()) {
            *out = Region {
                range: Range {
                    start: d.phys_start,
                    bytes: d.page_count.checked_mul(PAGE).unwrap_or(0),
                },
                attributes: d.att.bits(),
                kind: d.ty.0,
                reserved: 0,
            };
        }
        info.region_count = map.len() as u32;
    }
    // The kernel rejects an empty (including over-capacity) map before reuse.
    unsafe { paging::enter(info, image.entry) }
}
