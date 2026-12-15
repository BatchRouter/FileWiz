use std::path::PathBuf;

#[path = "src/icon.rs"]
mod icon;

fn main() -> std::io::Result<()> {
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-changed=src/icon.rs");
    println!("cargo:rerun-if-changed=assets/filewiz.rgba");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        return Ok(());
    }

    // Single 32-bit ICO image with the classic AND mask for Windows resource readers.
    let mut resource = vec![0, 0, 1, 0, 1, 0, 64, 64, 0, 0, 1, 0, 32, 0];
    let square = icon::SIZE as u32;
    let pixel_bytes = square * square * 4;
    let mask_bytes = square * (square.div_ceil(32) * 4);
    for value in [
        40 + pixel_bytes + mask_bytes,
        22,
        40,
        square,
        square * 2,
        0x00200001,
        0,
        pixel_bytes,
        0,
        0,
        0,
        0,
    ] {
        resource.extend(value.to_le_bytes());
    }
    for row in icon::pixels()
        .as_chunks::<{ icon::SIZE * 4 }>()
        .0
        .iter()
        .rev()
    {
        for pixel in row.as_chunks::<4>().0 {
            resource.extend([pixel[2], pixel[1], pixel[0], pixel[3]]);
        }
    }
    resource.resize(resource.len() + mask_bytes as usize, 0);

    let path = PathBuf::from(std::env::var_os("OUT_DIR").expect("Cargo provides OUT_DIR"))
        .join("FileWiz.ico");
    std::fs::write(&path, resource)?;
    winresource::WindowsResource::new()
        .set_icon(path.to_str().expect("Icon path is Unicode"))
        .set("ProductName", "FileWiz")
        .set("FileDescription", "FileWiz file manager")
        .set("OriginalFilename", "FileWiz.exe")
        .set("CompanyName", "BatchRouter")
        .compile_for("filewiz")
}
