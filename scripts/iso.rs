use super::{Result, build::Files, image};
use std::{fs, path::Path};

const SECTOR: usize = 2048;

fn both16(out: &mut Vec<u8>, value: u16) {
    out.extend_from_slice(&value.to_le_bytes());
    out.extend_from_slice(&value.to_be_bytes());
}

fn both32(out: &mut Vec<u8>, value: u32) {
    out.extend_from_slice(&value.to_le_bytes());
    out.extend_from_slice(&value.to_be_bytes());
}

fn record(name: &[u8], extent: u32, size: u32, directory: bool) -> Vec<u8> {
    let mut out = Vec::new();
    let len = 33 + name.len() + usize::from(name.len() % 2 == 0);
    out.push(len as u8);
    out.push(0);
    both32(&mut out, extent);
    both32(&mut out, size);
    out.extend_from_slice(&[126, 1, 1, 0, 0, 0, 0]);
    out.push(if directory { 2 } else { 0 });
    out.extend_from_slice(&[0, 0]);
    both16(&mut out, 1);
    out.push(name.len() as u8);
    out.extend_from_slice(name);
    if name.len() % 2 == 0 {
        out.push(0);
    }
    out
}

fn sector(data: &[u8]) -> Vec<u8> {
    let mut out = data.to_vec();
    out.resize(out.len().next_multiple_of(SECTOR), 0);
    out
}

fn path_table(big_endian: bool, root: u32, efi: u32, boot: u32) -> Vec<u8> {
    let mut out = Vec::new();
    for (name, extent, parent) in [
        (&b"\0"[..], root, 1u16),
        (b"EFI", efi, 1),
        (b"BOOT", boot, 2),
    ] {
        out.push(name.len() as u8);
        out.push(0);
        if big_endian {
            out.extend_from_slice(&extent.to_be_bytes());
            out.extend_from_slice(&parent.to_be_bytes());
        } else {
            out.extend_from_slice(&extent.to_le_bytes());
            out.extend_from_slice(&parent.to_le_bytes());
        }
        out.extend_from_slice(name);
        if name.len() % 2 == 1 {
            out.push(0);
        }
    }
    out
}

fn put(out: &mut [u8], offset: usize, data: &[u8]) {
    out[offset..offset + data.len()].copy_from_slice(data);
}

fn put_both32(out: &mut [u8], offset: usize, value: u32) {
    put(out, offset, &value.to_le_bytes());
    put(out, offset + 4, &value.to_be_bytes());
}

fn put_both16(out: &mut [u8], offset: usize, value: u16) {
    put(out, offset, &value.to_le_bytes());
    put(out, offset + 2, &value.to_be_bytes());
}

pub fn create(out: &Path, files: &Files, cmdline: &str) -> Result<()> {
    // The El Torito boot image is the same FAT volume os-image writes, so the
    // loader finds KERNEL.ELF and INITRD.CPIO next to BOOTX64.EFI.
    let esp_path = out.join("kazuos-esp.tmp.img");
    image::create(&esp_path, files, cmdline)?;
    let esp = fs::read(&esp_path)?;
    fs::remove_file(&esp_path)?;
    let loader = fs::read(&files.loader)?;
    let kernel = fs::read(&files.kernel)?;
    let initrd = image::initrd_bytes(files)?;

    // Fixed layout: descriptors, path tables, directories, catalog, data.
    let (pt_l, pt_m) = (19u32, 20u32);
    let (root, efi, boot, catalog) = (21u32, 22u32, 23u32, 24u32);
    let mut next = 25u32;
    let mut place = |len: usize| {
        let extent = next;
        next += len.div_ceil(SECTOR) as u32;
        extent
    };
    let esp_at = place(esp.len());
    let loader_at = place(loader.len());
    let kernel_at = place(kernel.len());
    let initrd_at = place(initrd.len());
    let total = next;

    let table_l = path_table(false, root, efi, boot);
    let table_m = path_table(true, root, efi, boot);

    let mut root_dir = Vec::new();
    root_dir.extend(record(b"\0", root, SECTOR as u32, true));
    root_dir.extend(record(b"\x01", root, SECTOR as u32, true));
    root_dir.extend(record(b"EFI", efi, SECTOR as u32, true));
    root_dir.extend(record(
        b"KERNEL.ELF;1",
        kernel_at,
        kernel.len() as u32,
        false,
    ));
    root_dir.extend(record(
        b"INITRD.CPIO;1",
        initrd_at,
        initrd.len() as u32,
        false,
    ));
    let mut efi_dir = Vec::new();
    efi_dir.extend(record(b"\0", efi, SECTOR as u32, true));
    efi_dir.extend(record(b"\x01", root, SECTOR as u32, true));
    efi_dir.extend(record(b"BOOT", boot, SECTOR as u32, true));
    let mut boot_dir = Vec::new();
    boot_dir.extend(record(b"\0", boot, SECTOR as u32, true));
    boot_dir.extend(record(b"\x01", efi, SECTOR as u32, true));
    boot_dir.extend(record(
        b"BOOTX64.EFI;1",
        loader_at,
        loader.len() as u32,
        false,
    ));
    boot_dir.extend(record(b"BOOT.IMG;1", esp_at, esp.len() as u32, false));

    let mut pvd = vec![0u8; SECTOR];
    pvd[0] = 1;
    put(&mut pvd, 1, b"CD001");
    pvd[6] = 1;
    put(&mut pvd, 40, b"KAZUOS                          ");
    put_both32(&mut pvd, 80, total);
    put_both16(&mut pvd, 120, 1);
    put_both16(&mut pvd, 124, 1);
    put_both16(&mut pvd, 128, SECTOR as u16);
    put_both32(&mut pvd, 132, table_l.len() as u32);
    put(&mut pvd, 140, &pt_l.to_le_bytes());
    put(&mut pvd, 148, &pt_m.to_be_bytes());
    let root_record = record(b"\0", root, SECTOR as u32, true);
    put(&mut pvd, 156, &root_record);
    for offset in [813, 830, 847, 864] {
        put(&mut pvd, offset, b"2026010100000000\0");
    }
    pvd[881] = 1;

    let mut boot_record = vec![0u8; SECTOR];
    boot_record[0] = 0;
    put(&mut boot_record, 1, b"CD001");
    boot_record[6] = 1;
    put(&mut boot_record, 7, b"EL TORITO SPECIFICATION");
    put(&mut boot_record, 71, &catalog.to_le_bytes());

    let mut terminator = vec![0u8; SECTOR];
    terminator[0] = 255;
    put(&mut terminator, 1, b"CD001");
    terminator[6] = 1;

    let mut catalog_data = vec![0u8; SECTOR];
    catalog_data[0] = 1;
    catalog_data[1] = 0xef;
    put(&mut catalog_data, 4, b"KazuOS");
    catalog_data[30] = 0x55;
    catalog_data[31] = 0xaa;
    let mut sum = 0u16;
    for i in (0..32).step_by(2) {
        if i != 28 {
            sum = sum.wrapping_add(u16::from_le_bytes([catalog_data[i], catalog_data[i + 1]]));
        }
    }
    put(&mut catalog_data, 28, &0u16.wrapping_sub(sum).to_le_bytes());
    catalog_data[32] = 0x88;
    let sectors = esp.len().div_ceil(512).min(0xffff) as u16;
    put(&mut catalog_data, 38, &sectors.to_le_bytes());
    put(&mut catalog_data, 40, &esp_at.to_le_bytes());

    let mut iso = vec![0u8; 16 * SECTOR];
    iso.extend_from_slice(&pvd);
    iso.extend_from_slice(&boot_record);
    iso.extend_from_slice(&terminator);
    iso.extend_from_slice(&sector(&table_l));
    iso.extend_from_slice(&sector(&table_m));
    iso.extend_from_slice(&sector(&root_dir));
    iso.extend_from_slice(&sector(&efi_dir));
    iso.extend_from_slice(&sector(&boot_dir));
    iso.extend_from_slice(&catalog_data);
    iso.extend_from_slice(&sector(&esp));
    iso.extend_from_slice(&sector(&loader));
    iso.extend_from_slice(&sector(&kernel));
    iso.extend_from_slice(&sector(&initrd));

    let path = out.join("kazuos.iso");
    fs::write(&path, &iso)?;
    eprintln!("ISO: {} ({} bytes)", path.display(), iso.len());
    Ok(())
}
