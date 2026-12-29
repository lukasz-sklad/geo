#!/bin/bash
# Dwuklik na Macu: wybór folderu ze zdjęciami, skan i edytor w przeglądarce.
PROGRAM="$(cd "$(dirname "$0")" && pwd)/geo-mapa"
PORT=47400

ZDJECIA=$(osascript -e 'POSIX path of (choose folder with prompt "Wybierz folder ze zdjęciami (podfoldery to kategorie)")' 2>/dev/null) || exit 0
MAPA="$HOME/Geo-mapa/$(basename "$ZDJECIA")"

if ! "$PROGRAM" skanuj "$ZDJECIA" "$MAPA"; then
  read -r -p "Naciśnij Enter, żeby zamknąć. "
  exit 1
fi

echo
echo "Strona do wysłania na serwer: $MAPA/strona"
"$PROGRAM" edytuj "$MAPA" "$PORT" &
EDYTOR=$!
trap 'kill "$EDYTOR" 2>/dev/null' EXIT
sleep 1
# Gdy port jest zajęty, działa tam inna mapa – jej nie otwieramy.
if kill -0 "$EDYTOR" 2>/dev/null; then
  open "http://localhost:$PORT/"
  echo "Gdy skończysz, zamknij to okno."
  wait "$EDYTOR"
else
  read -r -p "Edytor nie ruszył. Zamknij poprzednie okno Geo-mapy i spróbuj ponownie. Enter zamyka. "
  exit 1
fi
