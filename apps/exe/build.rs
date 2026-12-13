fn main() {
    if std::env::var_os("CARGO_CFG_WINDOWS").is_some() {
        use embed_manifest::manifest::ExecutionLevel;
        use embed_manifest::{embed_manifest, new_manifest};
        embed_manifest(
            new_manifest("Anathema.Installer")
                .requested_execution_level(ExecutionLevel::RequireAdministrator),
        )
        .expect("embed the admin manifest");
    }
    println!("cargo:rerun-if-changed=build.rs");
}
