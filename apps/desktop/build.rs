fn main() {
    println!("cargo::rerun-if-changed=icon.ico");
    // Does nothing for other targets than Windows.
    embed_resource::compile("icon.rc", embed_resource::NONE).manifest_optional().unwrap();
}
