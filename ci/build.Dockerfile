# Pinned toolchain and linker for the bundled server binaries, so CI can rebuild them
# byte for byte. Updating this image requires committing the rebuilt binaries
# (the Tests workflow uploads them as artifacts).
FROM rust:1.101.0-alpine3.24@sha256:35e1d77c3d3b5ba76e45a220f399bb331f6fdec5542b902bbbf76f4cd5c925ac
ENV CARGO_HOME=/cargo
WORKDIR /src
