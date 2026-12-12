//! Embed the application icon and version info in the Windows executable.
//!
//! If the resource compiler is not installed the build still succeeds, only
//! without the icon.

fn main() {
    println!("cargo:rerun-if-changed=assets/icon.ico");
    #[cfg(windows)]
    {
        let mut resource = winresource::WindowsResource::new();
        resource.set_icon("assets/icon.ico");
        resource.set("ProductName", "PicToRest");
        resource.set("FileDescription", "PicToRest - visor de fotos");
        resource.set("LegalCopyright", "MIT License");
        let _ = resource.compile();
    }
}
