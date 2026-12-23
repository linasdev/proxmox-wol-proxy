# syntax=docker/dockerfile:1

# ---- Build stage ----
FROM rust:1-trixie AS builder
WORKDIR /build

# aws-lc-sys (pulled in by rustls) needs cmake
RUN apt-get update \
    && apt-get install -y --no-install-recommends cmake \
    && rm -rf /var/lib/apt/lists/*

COPY . .
RUN cargo build --release

# ---- Runtime stage ----
FROM debian:trixie-slim
RUN apt-get update \
    && apt-get install -y --no-install-recommends ca-certificates \
    && rm -rf /var/lib/apt/lists/* \
    && useradd --system --create-home --shell /usr/sbin/nologin pwp

COPY --from=builder /build/target/release/proxmox-wol-proxy /usr/local/bin/proxmox-wol-proxy

USER pwp
WORKDIR /app
ENV RUST_LOG=info
EXPOSE 8080

ENTRYPOINT ["proxmox-wol-proxy"]
