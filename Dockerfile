FROM rust:1.75-slim-bookworm AS builder

RUN apt-get update && apt-get install -y pkg-config libssl-dev && rm -rf /var/lib/apt/lists/*

WORKDIR /app
COPY . .

RUN cargo build --release -p openkontrol-daemon

FROM debian:bookworm-slim

RUN apt-get update && apt-get install -y ca-certificates && rm -rf /var/lib/apt/lists/*

COPY --from=builder /app/target/release/openkontrol-daemon /usr/local/bin/
COPY --from=builder /app/config.json /etc/openkontrol/config.json

EXPOSE 8080 9000 50000/udp

ENTRYPOINT ["openkontrol-daemon", "--config", "/etc/openkontrol/config.json"]
