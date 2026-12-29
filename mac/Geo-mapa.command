#!/bin/bash
# Dwuklik na Macu: wybór folderu ze zdjęciami, potem mapa i edytor w przeglądarce.
PROGRAM="$(cd "$(dirname "$0")" && pwd)/geo-mapa"

ZDJECIA=$(osascript -e 'POSIX path of (choose folder with prompt "Wybierz folder ze zdjęciami (podfoldery to kategorie)")' 2>/dev/null) || exit 0
echo "Gdy skończysz, zamknij to okno."
"$PROGRAM" "$ZDJECIA" || read -r -p "Naciśnij Enter, żeby zamknąć. "
