use super::{Result, build::Files};
use std::{
    fs::File,
    io::{self, Cursor, Seek},
    path::Path,
};

// Executable header, matching kazuos_image_format: magic,
// version 1, ELF offset 16, reserved zero. Apps are KXE in
// /bin, drivers are KDM in /drv.
fn header(magic: &[u8; 4]) -> [u8; 16] {
    let mut header = [0u8; 16];
    header[..4].copy_from_slice(magic);
    header[4..8].copy_from_slice(&1u32.to_le_bytes());
    header[8..12].copy_from_slice(&16u32.to_le_bytes());
    header
}

pub fn initrd_bytes(files: &Files) -> Result<Vec<u8>> {
    // (path in image, host file, header magic)
    let mut apps = vec![
        ("bin/init.kxe".to_string(), &files.init, b"KXE\0"),
        ("bin/desktop.kxe".to_string(), &files.desktop, b"KXE\0"),
    ];
    apps.extend(
        files
            .clients
            .iter()
            .map(|(name, path)| (format!("bin/{name}.kxe"), path, b"KXE\0")),
    );
    apps.extend(
        files
            .drivers
            .iter()
            .map(|(name, path)| (format!("drv/{name}.kdm"), path, b"KDM\0")),
    );
    let mut archive = Cursor::new(Vec::new());
    for (i, (path_in_image, path, magic)) in apps.into_iter().enumerate() {
        let mut app = File::open(path)?;
        let len = u32::try_from(app.metadata()?.len())? + 16;
        let mut member = cpio::newc::Builder::new(&path_in_image)
            .ino(i as u32 + 1)
            .mode(0o100755)
            .nlink(1)
            .write(archive, len);
        io::Write::write_all(&mut member, &header(magic))?;
        io::copy(&mut app, &mut member)?;
        archive = member.finish()?;
    }
    Ok(cpio::newc::trailer(archive)?.into_inner())
}

pub fn create(path: &Path, files: &Files, cmdline: &str) -> Result<()> {
    let mut disk = File::options()
        .read(true)
        .write(true)
        .create(true)
        .truncate(true)
        .open(path)?;
    let mut loader = File::open(&files.loader)?;
    let mut kernel = File::open(&files.kernel)?;
    let mut apps = vec![("init", &files.init), ("desktop", &files.desktop)];
    apps.extend(files.clients.iter().map(|(name, path)| (*name, path)));
    apps.extend(files.drivers.iter().map(|(name, path)| (*name, path)));
    let mut size = loader.metadata()?.len() + kernel.metadata()?.len();
    for (_, path) in &apps {
        size += path.metadata()?.len()
    }
    disk.set_len((size + 16 * 1024 * 1024).next_multiple_of(1024 * 1024))?;
    fatfs::format_volume(
        &mut disk,
        fatfs::FormatVolumeOptions::new().volume_label(*b"KAZUOS     "),
    )?;
    disk.rewind()?;
    let fs = fatfs::FileSystem::new(disk, fatfs::FsOptions::new())?;
    {
        let root = fs.root_dir();
        let boot = root.create_dir("EFI")?.create_dir("BOOT")?;
        io::copy(&mut loader, &mut boot.create_file("BOOTX64.EFI")?)?;
        io::copy(&mut kernel, &mut root.create_file("KERNEL.ELF")?)?;
        io::copy(
            &mut Cursor::new(initrd_bytes(files)?),
            &mut root.create_file("INITRD.CPIO")?,
        )?;
        // Kernel command line, read by the loader from the boot
        // volume. Always written, empty when not specified.
        io::copy(
            &mut Cursor::new(cmdline.as_bytes()),
            &mut root.create_file("CMDLINE.TXT")?,
        )?;
    }
    fs.unmount()?;
    eprintln!("FAT: {}", path.display());
    Ok(())
}
