# ADR-0019: Nightly Rust for fuzzing only

Status: accepted

`make fuzz` runs the converter's fuzz targets with `cargo +nightly fuzz`: libFuzzer needs the
sanitizer flags only nightly accepts. Everything else, the check that the targets still build
included, uses the stable toolchain pinned in `rust-toolchain.toml`. The targets live in
`crates/confed-converter/fuzz`, a workspace of its own as cargo-fuzz lays it out, without a
`Cargo.lock`, so their build is not part of the workspace's.
