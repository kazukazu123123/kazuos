use super::{Result, build::Files};
use std::{
    fs::File,
    io::{self, Cursor, Seek},
    path::Path,
};

pub fn initrd_bytes(files: &Files) -> Result<Vec<u8>> {
    let mut apps = vec![
        ("init", &files.init),
        ("desktop", &files.desktop),
        ("rtc", &files.rtc),
    ];
    apps.extend(files.clients.iter().map(|(name, path)| (*name, path)));
    let mut archive = Cursor::new(Vec::new());
    for (i, (name, path)) in apps.into_iter().enumerate() {
        let mut app = File::open(path)?;
        let len = u32::try_from(app.metadata()?.len())?;
        let path_in_image = format!("bin/{name}");
        let mut member = cpio::newc::Builder::new(&path_in_image)
            .ino(i as u32 + 1)
            .mode(0o100755)
            .nlink(1)
            .write(archive, len);
        io::copy(&mut app, &mut member)?;
        archive = member.finish()?;
    }
    Ok(cpio::newc::trailer(archive)?.into_inner())
}

pub fn create(path: &Path, files: &Files) -> Result<()> {
    let mut disk = File::options()
        .read(true)
        .write(true)
        .create(true)
        .truncate(true)
        .open(path)?;
    let mut loader = File::open(&files.loader)?;
    let mut kernel = File::open(&files.kernel)?;
    let mut apps = vec![
        ("init", &files.init),
        ("desktop", &files.desktop),
        ("rtc", &files.rtc),
    ];
    apps.extend(files.clients.iter().map(|(name, path)| (*name, path)));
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
    }
    fs.unmount()?;
    eprintln!("FAT: {}", path.display());
    Ok(())
}
