// Іконка й відомості про програму всередині damask-harness.exe (Провідник, панель задач, ярлики).
fn main() {
    println!("cargo:rerun-if-changed=assets/damask.ico");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        let mut res = winresource::WindowsResource::new();
        res.set_icon("assets/damask.ico")
            .set("ProductName", "Damask Harness")
            .set("FileDescription", "Damask Harness")
            .set("CompanyName", "Damask")
            .set("LegalCopyright", "Damask Harness");
        if let Err(e) = res.compile() {
            println!("cargo:warning=icon not embedded: {e}");
        }
    }
}
