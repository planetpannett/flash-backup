// Embeds the icon and the Windows manifest (admin rights, per-monitor DPI, modern controls)
// into FlashBackupSetup.exe.
fn main() {
    println!("cargo:rerun-if-changed=icon.ico");
    println!("cargo:rerun-if-changed=logo.png");
    println!("cargo:rerun-if-changed=setup.manifest");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        let mut res = winresource::WindowsResource::new();
        res.set_icon("icon.ico");
        res.set_manifest_file("setup.manifest");
        res.set("ProductName", "Flash Backup");
        res.set("FileDescription", "Flash Backup Setup");
        res.set("CompanyName", "Flash");
        if let Err(e) = res.compile() {
            panic!("could not embed the icon/manifest (is the Windows SDK installed?): {e}");
        }
    }
}
