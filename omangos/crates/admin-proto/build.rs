//! Compiles `proto/admin.proto` into the tonic client/server stubs at build time.
//! Requires `protoc` on the build host.

fn main() -> Result<(), Box<dyn std::error::Error>> {
    tonic_prost_build::configure()
        .build_client(true)
        .build_server(true)
        .compile_protos(&["proto/admin.proto"], &["proto"])?;
    Ok(())
}
