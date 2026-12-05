FROM rust:1-bookworm AS builder

RUN apt-get update && \
    apt-get install -y --no-install-recommends cmake pkg-config && \
    rm -rf /var/lib/apt/lists/*

WORKDIR /build

COPY Cargo.toml Cargo.lock* ./
COPY src ./src

RUN cargo build --release

FROM debian:bookworm-slim

RUN apt-get update && \
    apt-get install -y --no-install-recommends ca-certificates tzdata && \
    rm -rf /var/lib/apt/lists/*

WORKDIR /app

# Install binary outside /app so docker-compose's .:/app bind mount does not shadow it
COPY --from=builder /build/target/release/funky-monkey-friday /usr/local/bin/funky-monkey-friday
COPY appsettings.json ./
COPY FunkyMonkeyGifs ./FunkyMonkeyGifs
COPY sounds ./sounds
COPY media ./media

CMD ["/usr/local/bin/funky-monkey-friday"]
