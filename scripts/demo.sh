#!/bin/zsh
# Viser fram Rust Chat uten internett: en lokal demoserver og to vinduer, Even og
# Kari. Rører ikke den ekte serveren, kontoene eller innstillingene dine.
#   scripts/demo.sh
set -euo pipefail
cd "${0:A:h}/.."
echo "Bygger …"
cargo build --release -q -p rust-chat-app -p rust-chat --bin rust-chat-app --bin demo
DIR="$PWD/target/demo"
rm -rf "$DIR"
mkdir -p "$DIR"
./target/release/demo "$DIR" &
PIDS=($!)
trap 'kill $PIDS 2>/dev/null' EXIT INT TERM
for i in {1..50}; do [[ -f "$DIR/kari/rust-chat/siste-server.txt" ]] && break; sleep 0.1; done
XDG_CONFIG_HOME="$DIR/even" ./target/release/rust-chat-app &
EVEN=$!
PIDS+=($EVEN)
sleep 1
XDG_CONFIG_HOME="$DIR/kari" ./target/release/rust-chat-app &
KARI=$!
PIDS+=($KARI)
echo "Lukk begge vinduene (eller trykk Ctrl+C) for å avslutte demoen."
wait $EVEN $KARI || true
