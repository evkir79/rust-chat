#!/bin/zsh
# Prøv koden slik den er nå, uten å røre den ekte chatten: egen testserver med
# eksempelbrukere, egne innstillinger og et vindu merket TEST.
# Lagrer du en endring i koden, bygges den og vinduet åpnes på nytt av seg selv.
#   scripts/test.sh      ett vindu (Even)
#   scripts/test.sh 2    to vinduer (Even og Kari), for å chatte med deg selv
cd "${0:A:h}/.." || exit 1
DIR="$PWD/target/test"
BIN="$PWD/target/prove"
PORT=8091
STAMP="$DIR/bygget"
WHO=(even)
[[ "${1:-}" == 2 ]] && WHO=(even kari)
SERVER=
APPS=()
mkdir -p "$DIR"

stop_apps() { (( $#APPS )) && kill $APPS 2>/dev/null; APPS=() }
stop_all() { stop_apps; [[ -n $SERVER ]] && kill $SERVER 2>/dev/null; SERVER= }
trap 'stop_all' EXIT
trap 'exit 0' INT TERM

build() {
  # Tiden settes før byggingen, så det du lagrer underveis også blir med.
  touch "$STAMP"
  cargo build --profile prove -q -p rust-chat-app -p rust-chat --bin rust-chat-app --bin demo
}

start_server() {
  rm -rf "$DIR/server"
  rm -f "$DIR"/*/rust-chat/siste-server.txt(N)
  "$BIN/demo" "$DIR" $PORT >"$DIR/server.log" 2>&1 &
  SERVER=$!
  for i in {1..100}; do
    [[ -f "$DIR/kari/rust-chat/siste-server.txt" ]] && return 0
    kill -0 $SERVER 2>/dev/null || break
    sleep 0.1
  done
  echo "Testserveren startet ikke. Er en annen test åpen? Se $DIR/server.log:"
  tail -3 "$DIR/server.log"
  return 1
}

start_apps() {
  for who in $WHO; do
    XDG_CONFIG_HOME="$DIR/$who" RUST_CHAT_TEST=1 "$BIN/rust-chat-app" &
    APPS+=($!)
  done
}

echo "Bygger … (første gang tar det noen minutter)"
build || { echo; echo "Bygget feilet. Se feilen over."; exit 1; }
start_server || exit 1
start_apps
echo
echo "Testen kjører. Endre koden og lagre, så åpnes den nye versjonen av seg selv."
echo "Lukk vinduet (Cmd+Q) eller trykk Ctrl+C her for å avslutte."

while sleep 1; do
  alive=0
  for pid in $APPS; do kill -0 $pid 2>/dev/null && alive=1; done
  (( alive )) || break
  changed=$(find app/src app/Cargo.toml src Cargo.toml -type f -newer "$STAMP")
  [[ -z $changed ]] && continue
  echo
  echo "Endret: ${changed%%$'\n'*}. Bygger …"
  if build; then
    stop_apps
    if print -r -- "$changed" | grep -qE '^(src/|Cargo.toml)'; then
      kill $SERVER 2>/dev/null
      wait $SERVER 2>/dev/null
      start_server || exit 1
    fi
    start_apps
    echo "Klar."
  else
    echo "[!] Koden bygger ikke ennå, så den forrige versjonen står åpen. Rett feilen og lagre."
  fi
done
echo "Testen er avsluttet."
