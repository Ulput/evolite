//! The installer's icon and its manifest (Windows): the manifest asks for no administrator
//! rights. The icon is the app's, drawn by evolite-ui's `examples/app_icon.rs`; before it is
//! there, nothing is embedded.

fn main() {
    println!("cargo:rerun-if-changed=setup.rc");
    println!("cargo:rerun-if-changed=setup.manifest");
    println!("cargo:rerun-if-changed=../evolite-ui/assets/app/evolite-app.ico");
    #[cfg(windows)]
    if std::path::Path::new("../evolite-ui/assets/app/evolite-app.ico").exists() {
        embed_resource::compile_for("setup.rc", ["evolite-setup"], embed_resource::NONE)
            .manifest_required()
            .expect("the installer's resources");
    }
}
