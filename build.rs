fn main() {
    println!("cargo:rerun-if-changed=res");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        return;
    }
    let version = std::env::var("CARGO_PKG_VERSION").expect("set by cargo");
    let commas = version.replace('.', ",") + ",0";
    embed_resource::compile(
        "res/steep.rc",
        &[
            format!("STEEP_VERSION_COMMAS={commas}"),
            format!("STEEP_VERSION_STRING=\"{version}\""),
        ],
    )
    .manifest_required()
    .expect("failed to embed the Windows resources");
}
