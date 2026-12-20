fn main() {
    // Rebuild when translations change: `rust_i18n::i18n!` embeds them at
    // compile time, and Cargo does not see the YAML files on its own.
    println!("cargo:rerun-if-changed=locales");

    // Windows: embed the app icon as resource 1, which GPUI loads for the
    // window and taskbar. A no-op for other targets.
    println!("cargo:rerun-if-changed=resources/peekmq.rc");
    println!("cargo:rerun-if-changed=resources/peekmq.ico");
    embed_resource::compile("resources/peekmq.rc", embed_resource::NONE)
        .manifest_optional()
        .expect("embed the Windows icon resource");
}
