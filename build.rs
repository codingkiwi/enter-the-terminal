//! Gives the Windows program file its icon, drawn by the same code that
//! draws the window icon.

#[path = "src/icon.rs"]
mod icon;

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-changed=src/icon.rs");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        return;
    }
    let path = std::path::PathBuf::from(std::env::var("OUT_DIR").unwrap()).join("hackterm.ico");
    std::fs::write(&path, icon::ico()).expect("write icon");
    let mut resource = winresource::WindowsResource::new();
    resource.set_icon(path.to_str().expect("icon path"));
    // Without a resource compiler the program still builds, just without an icon.
    if let Err(err) = resource.compile() {
        println!("cargo:warning=program icon not embedded: {err}");
    }
}
