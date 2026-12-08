# Build from the repository root:
#   docker build -f packaging/gateway/Dockerfile -t yap-gateway .
FROM rust:1-bookworm AS builder
WORKDIR /src
COPY . .
RUN cargo build --locked --release -p yap-gateway

FROM debian:bookworm-slim
RUN apt-get update \
    && apt-get install -y --no-install-recommends ca-certificates \
    && rm -rf /var/lib/apt/lists/*
COPY --from=builder /src/target/release/yap-gateway /usr/local/bin/yap-gateway
COPY packaging/gateway/gateway.example.toml /etc/yap/gateway.toml
EXPOSE 8080
ENTRYPOINT ["/usr/local/bin/yap-gateway", "/etc/yap/gateway.toml"]
