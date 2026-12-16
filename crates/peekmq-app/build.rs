//! Rebuild when translations change: `rust_i18n::i18n!` embeds them at
//! compile time, and Cargo does not see the YAML files on its own.
fn main() {
    println!("cargo:rerun-if-changed=locales");
}
