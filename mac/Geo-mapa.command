#!/bin/bash
# Dwuklik na Macu: program pyta o folder ze zdjęciami, robi mapę i otwiera edytor w przeglądarce.
echo "Gdy skończysz, zamknij to okno."
"$(cd "$(dirname "$0")" && pwd)/geo-mapa" || read -r -p "Naciśnij Enter, żeby zamknąć. "
