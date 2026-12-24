fn main(){
 println!("cargo:rerun-if-changed=test-common-controls.manifest");
 if std::env::var("CARGO_CFG_TARGET_OS").as_deref()==Ok("windows")&&std::env::var("CARGO_CFG_TARGET_ENV").as_deref()==Ok("msvc"){
    let input=std::path::PathBuf::from(std::env::var_os("CARGO_MANIFEST_DIR").unwrap()).join("test-common-controls.manifest");
    // Own standalone test executable must opt into Common Controls v6.
    // Tauri executable has its separately built pinned default v6 manifest.
    println!("cargo:rustc-link-arg=/MANIFEST:EMBED");
    println!("cargo:rustc-link-arg=/MANIFESTINPUT:{}",input.display());
 }
}
