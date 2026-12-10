# Pinned toolchain and linker for the bundled server binaries, so CI can rebuild them
# byte for byte. Updating this image requires committing the rebuilt binaries
# (the Tests workflow uploads them as artifacts).
FROM rust:1.100.1-alpine3.24@sha256:18f976945a72e7862f00f6aa3b3c96e4abb0db4316dbb098498b0eb1b936c915
ENV CARGO_HOME=/cargo
WORKDIR /src
