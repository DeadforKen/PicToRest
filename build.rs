//! Embed the application icon and version info in the Windows executable.
//!
//! If the resource compiler is not installed the build still succeeds, only
//! without the icon and the version block.

fn main() {
    println!("cargo:rerun-if-changed=assets/icon.ico");
    println!("cargo:rerun-if-changed=build.rs");
    #[cfg(windows)]
    {
        let version = env!("CARGO_PKG_VERSION");
        let mut resource = winresource::WindowsResource::new();
        resource.set_icon("assets/icon.ico");
        resource.set("ProductName", "PicToRest");
        resource.set("CompanyName", "PicToRest");
        resource.set("FileDescription", "PicToRest - visor de fotos");
        resource.set("InternalName", "pictorest");
        resource.set("OriginalFilename", "pictorest.exe");
        resource.set("ProductVersion", version);
        resource.set("FileVersion", version);
        resource.set("LegalCopyright", "MIT License");
        let _ = resource.compile();
    }
}
