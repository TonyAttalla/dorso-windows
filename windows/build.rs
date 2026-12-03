fn main() {
    println!("cargo:rerun-if-changed=assets/dorso.rc");
    println!("cargo:rerun-if-changed=assets/dorso.ico");
    println!("cargo:rerun-if-changed=assets/dorso.manifest");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        embed_resource::compile("assets/dorso.rc", embed_resource::NONE);
    }
}
