// Puts the icon and version details into the Windows exe, so Explorer,
// the taskbar and the installer show them.
fn main() {
    println!("cargo:rerun-if-changed=assets/icon.ico");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        let mut res = winresource::WindowsResource::new();
        res.set_icon("assets/icon.ico")
            .set("ProductName", "뚝딱캐드")
            .set("FileDescription", "뚝딱캐드 — 무료 2D/3D CAD")
            .set("LegalCopyright", "GPL-3.0-or-later");
        if let Err(e) = res.compile() {
            println!("cargo:warning=아이콘을 넣지 못했습니다: {e}");
        }
    }
}
