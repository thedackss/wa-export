//! Adds the icon and the version to the Windows program.

fn main() {
    println!("cargo:rerun-if-changed=windows");
    if std::env::var("CARGO_CFG_WINDOWS").is_err() {
        return;
    }
    let version = env!("CARGO_PKG_VERSION");
    embed_resource::compile(
        "windows/wa-export.rc",
        [
            format!("WA_VERSION={},0", version.replace('.', ",")),
            format!("WA_VERSION_TEXT=\"{version}\""),
        ],
    )
    .manifest_optional()
    .expect("the icon could not be added");
}
