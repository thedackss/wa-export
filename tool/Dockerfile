FROM rust:1-bookworm AS builder

WORKDIR /app
COPY Cargo.toml Cargo.lock build.rs ./
COPY src ./src
RUN cargo build --release

FROM debian:bookworm-slim

RUN apt-get update && apt-get install -y --no-install-recommends \
    ffmpeg ca-certificates \
    && rm -rf /var/lib/apt/lists/*

COPY --from=builder /app/target/release/wa-export /usr/local/bin/wa-export

ENV WA_EXPORT_DATA_DIR=/data \
    WA_EXPORT_OUT_DIR=/exports

VOLUME ["/data", "/exports"]

ENTRYPOINT ["wa-export"]
