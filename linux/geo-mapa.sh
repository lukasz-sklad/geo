#!/bin/bash
# Uruchamianie z ikony: „edytuj” (domyślnie) albo „wyslij”. Okno zostaje otwarte, żeby było widać wynik.
PROGRAM="$(cd "$(dirname "$(readlink -f "$0")")/.." && pwd)/target/release/geo-mapa"
MAPY="$HOME/Geo-mapa"

koniec() { echo; read -r -p "Enter zamyka okno. "; exit; }

if [ "$1" != wyslij ]; then
  if curl -s -m 2 -o /dev/null http://localhost:47400/; then
    xdg-open http://localhost:47400/ >/dev/null 2>&1 # edytor już działa, wystarczy go pokazać
    exit
  fi
  echo "Wybierz folder ze zdjęciami. Gdy skończysz, zamknij to okno."
  "$PROGRAM" || koniec
  exit
fi

mapy=()
for m in "$MAPY"/*/stan.json; do [ -f "$m" ] && mapy+=("$(basename "$(dirname "$m")")"); done
case ${#mapy[@]} in
  0) echo "Nie ma jeszcze żadnej mapy. Najpierw uruchom Geo-mapę."; koniec ;;
  1) mapa=${mapy[0]} ;;
  *)
    lista=(); for m in "${mapy[@]}"; do lista+=("$m" "$m"); done
    mapa=$(kdialog --title "Geo-mapa" --menu "Którą mapę wysłać do internetu?" "${lista[@]}" 2>/dev/null) || exit ;;
esac
echo "Mapa: $mapa"
"$PROGRAM" wyslij "$MAPY/$mapa"
koniec
