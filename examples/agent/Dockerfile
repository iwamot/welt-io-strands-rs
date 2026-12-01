# Builds for the platform Docker builds on: linux/arm64 or linux/amd64, both of
# which AgentCore Runtime runs. The images are public, so no registry login is
# needed.
FROM rust:1.100.1-slim-trixie@sha256:391b75c3f92c9be38199a8c5b93a4e05394f1b33e288aac99f327706f918a578 AS builder
# The build context is the repository root, so the agent builds against the
# adapter in the same checkout: docker build -f examples/agent/Dockerfile .
WORKDIR /app
COPY Cargo.toml Cargo.lock README.md ./
COPY src ./src
COPY examples/agent/Cargo.toml examples/agent/Cargo.lock examples/agent/
COPY examples/agent/src examples/agent/src
WORKDIR /app/examples/agent
RUN cargo build --release --locked

# glibc and libgcc for the binary, CA certificates for TLS, and a non-root user.
FROM gcr.io/distroless/cc-debian13:nonroot@sha256:29ee70762214fe8190cea04ef1c0a84a8365879e047ce8f911ae5a5ab2355fa2
COPY --from=builder /app/examples/agent/target/release/welt-io-strands-example-agent /usr/local/bin/agent
EXPOSE 8080
ENTRYPOINT ["/usr/local/bin/agent"]
