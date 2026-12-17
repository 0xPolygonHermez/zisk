fn main() -> Result<(), Box<dyn std::error::Error>> {
    tonic_prost_build::configure()
        .build_server(true)
        .build_client(true)
        .compile_well_known_types(false)
        .disable_comments(["."])
        .extern_path(".google.protobuf.Timestamp", "::prost_types::Timestamp")
        .compile_protos(&["proto/zisk_coordinator_admin.proto"], &["proto/"])?;

    println!("cargo:rerun-if-changed=proto/zisk_coordinator_admin.proto");
    Ok(())
}
