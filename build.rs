fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-changed=assets/filewiz.ico");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        return;
    }
    winresource::WindowsResource::new()
        .set_icon("assets/filewiz.ico")
        .set("ProductName", "FileWiz")
        .set("FileDescription", "FileWiz file manager")
        .set("OriginalFilename", "FileWiz.exe")
        .set("CompanyName", "BatchRouter")
        .compile_for("filewiz")
        .expect("compile FileWiz Windows resources");
}
