fn main() {
    println!("cargo:rerun-if-changed=assets/icon.ico");
    // Embed the app icon + version info into glimpse.exe (only when building on Windows).
    #[cfg(windows)]
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        let mut res = winresource::WindowsResource::new();
        res.set_icon("assets/icon.ico");
        res.set("ProductName", "Glimpse");
        res.set(
            "FileDescription",
            "Glimpse — screenshots, including full scrolling pages",
        );
        if let Err(e) = res.compile() {
            println!("cargo:warning=could not embed icon: {e}");
        }
    }
}
