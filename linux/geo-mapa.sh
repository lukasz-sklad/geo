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
    pytanie="Którą mapę wysłać do internetu?"
    if command -v kdialog >/dev/null; then
      lista=(); for m in "${mapy[@]}"; do lista+=("$m" "$m"); done
      mapa=$(kdialog --title "Geo-mapa" --menu "$pytanie" "${lista[@]}" 2>/dev/null) || exit
    elif command -v zenity >/dev/null; then
      mapa=$(zenity --list --title="Geo-mapa" --text="$pytanie" --column="Mapa" "${mapy[@]}" 2>/dev/null) || exit
    else
      echo "$pytanie"
      PS3="Numer mapy: "
      select mapa in "${mapy[@]}"; do [ -n "$mapa" ] && break; done
    fi
    [ -n "$mapa" ] || { echo "Nic nie wybrano."; koniec; } ;;
esac
echo "Mapa: $mapa"
"$PROGRAM" wyslij "$MAPY/$mapa"
koniec
