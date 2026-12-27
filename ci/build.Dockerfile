# Pinned toolchain and linker for the bundled server binaries, so CI can rebuild them
# byte for byte. Updating this image requires committing the rebuilt binaries
# (the Tests workflow uploads them as artifacts).
FROM rust:1.100.1-alpine3.24@sha256:8dff9d92dbf2ec89a5f1dca2cc9f1e8fff245268023e8697a1c219c5c175f31d
ENV CARGO_HOME=/cargo
WORKDIR /src
