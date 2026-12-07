// Embeds the icon, version details and the Windows manifest (per-monitor DPI, modern controls)
// into FlashBackup.exe.
fn main() {
    println!("cargo:rerun-if-changed=icon.ico");
    println!("cargo:rerun-if-changed=app.manifest");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        let mut res = winresource::WindowsResource::new();
        res.set_icon("icon.ico");
        res.set_manifest_file("app.manifest");
        res.set("ProductName", "Flash Backup");
        res.set("FileDescription", "Flash Backup");
        res.set("CompanyName", "Flash");
        res.set("LegalCopyright", "planetpannett");
        if let Err(e) = res.compile() {
            panic!("could not embed the icon/manifest (is the Windows SDK installed?): {e}");
        }
    }
}
