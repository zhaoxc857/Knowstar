fn main() {
    println!("cargo:rerun-if-changed=../../../agents");
    println!("cargo:rerun-if-changed=../../../skills");
    println!("cargo:rerun-if-changed=migrations");
    println!("cargo:rerun-if-changed=assets");
    println!("cargo:rerun-if-changed=icons");
    tauri_build::build()
}
