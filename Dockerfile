# Bare serveren. Appen og terminalklienten bygges ikke her.
# Se docs/SERVER.md for hvordan den kjøres.

FROM rust:1-slim-trixie AS build
WORKDIR /src
COPY . .
RUN cargo build --release --locked -p rust-chat --bin rust-chat

FROM debian:trixie-slim
# Sertifikatene trengs bare av Claude-boten.
RUN apt-get update \
    && apt-get install -y --no-install-recommends ca-certificates \
    && rm -rf /var/lib/apt/lists/* \
    && useradd --uid 10001 --create-home --home-dir /data chat \
    && chmod 700 /data
COPY --from=build /src/target/release/rust-chat /usr/local/bin/rust-chat-server
USER chat
# Alle filene serveren lagrer, har stier relative til arbeidsmappen.
WORKDIR /data
VOLUME /data
ENV CHAT_ADDR=0.0.0.0:8080
EXPOSE 8080/tcp 8080/udp
CMD ["rust-chat-server"]
