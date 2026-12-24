fn main() {
    // Rebuild embedded frontend assets when the generated bundle changes.
    println!("cargo:rerun-if-changed=../dist");
    tauri_build::build();
}