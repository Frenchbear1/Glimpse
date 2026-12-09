fn main() {
    println!("cargo:rerun-if-changed=assets/icon.ico");
    println!("cargo:rerun-if-env-changed=GITHUB_SHA");
    // A per-build id, so a newer Glimpse can tell an older tray service is still running.
    let id = std::env::var("GITHUB_SHA")
        .map(|s| s.chars().take(7).collect::<String>())
        .unwrap_or_else(|_| {
            let t = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_secs())
                .unwrap_or(0);
            format!("dev{t}")
        });
    println!("cargo:rustc-env=GLIMPSE_BUILD={id}");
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
