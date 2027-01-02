fn main() -> Result<(), Box<dyn std::error::Error>> {
    println!("cargo:rerun-if-changed=proto/db.proto");
    println!("cargo:rerun-if-changed=proto/admin.proto");
    let schema = protox::compile(["proto/db.proto", "proto/admin.proto"], ["proto"])?;
    tonic_prost_build::configure()
        .build_transport(false)
        .build_server(std::env::var_os("CARGO_FEATURE_SERVER").is_some())
        .bytes(".")
        .compile_fds(schema)?;
    Ok(())
}
