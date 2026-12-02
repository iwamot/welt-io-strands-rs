# Builds for the platform Docker builds on: linux/arm64 or linux/amd64, both of
# which AgentCore Runtime runs. The images are public, so no registry login is
# needed.
FROM rust:1.100.1-slim-trixie@sha256:391b75c3f92c9be38199a8c5b93a4e05394f1b33e288aac99f327706f918a578 AS builder
# The build context is the repository root, so the agent builds against the
# adapter in the same checkout: docker build -f examples/harness/Dockerfile .
WORKDIR /app
COPY Cargo.toml Cargo.lock README.md ./
COPY src ./src
COPY examples/harness/Cargo.toml examples/harness/Cargo.lock examples/harness/
COPY examples/harness/src examples/harness/src
WORKDIR /app/examples/harness
RUN cargo build --release --locked

# The shell and web-fetch tools run `sh` and `curl`, so the image carries a
# shell, coreutils, curl, and CA certificates along with glibc for the binary.
FROM buildpack-deps:trixie-curl@sha256:7b0be211f92be19e2698686857d77f3e2aaab4e61c5a7ad1b2c38d99032e4be0
COPY --from=builder /app/examples/harness/target/release/welt-io-strands-example-harness /usr/local/bin/agent
USER 65532:65532
EXPOSE 8080
ENTRYPOINT ["/usr/local/bin/agent"]
