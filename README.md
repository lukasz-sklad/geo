# geo-mapa

Mapa Google ze zdjęć w folderach. Folder to kategoria, folder w nim to podkategoria, a zdjęcia
leżące wprost w wybranym folderze dostają kategorię z jego nazwy. Oryginały są tylko czytane.

```sh
cargo build --release
target/release/geo-mapa                                      # okno wyboru folderu
target/release/geo-mapa <folder-zdjęć>                       # wszystko naraz: mapa w ~/Geo-mapa/<nazwa> i edytor

# albo krok po kroku
target/release/geo-mapa skanuj <folder-zdjęć> mapy/<nazwa>   # także po dołożeniu folderów
target/release/geo-mapa edytuj mapy/<nazwa>                  # zdjęcia bez GPS: zaznacz i kliknij na mapie
target/release/geo-mapa buduj  mapy/<nazwa>                  # po zmianie ustawienia.json
```

W `mapy/<nazwa>`:

| Plik | Co to jest |
|---|---|
| `strona/` | gotowa strona; na serwer idzie jej kopia `do-wyslania/`, robiona przed pytaniem o zgodę |
| `ustawienia.json` | tytuł, klucz Google, adres strony |
| `stan.json` | ręczne pozycje i kolory – **zrób kopię zapasową** |
| `eksport/` | `punkty.csv` do Excela, `mapa.kml` do Google Earth i Moich Map Google (oba także do pobrania ze strony), `bez_pozycji.csv` |
| `obrazy/` | zmniejszone zdjęcia bez EXIF, odtwarzane przez `skanuj` |

## Nazwa i tekst zdjęcia

W edytorze kliknij pinezkę albo miniaturę zdjęcia, które jest już na mapie. Obok zdjęcia wpisujesz nazwę i tekst;
zapisują się po wyjściu z pola. Bez nazwy widać nazwę pliku.

## Wersje

Każda paczka przekazana komuś ma następny numer: `v2027.1`, `v2027.2` itd. Zmienia się go w `version` w `Cargo.toml`
(`2027.2.0` to `v2027.2`). Numer widać w nazwie paczki, w oknie Terminala i na dole menu edytora, a na stronie klienta nie.

## Mac

Rozpakuj `Geo-mapa-mac.zip` i kliknij dwukrotnie `Geo-mapa.command`. Wybierasz folder ze zdjęciami, a program robi mapę
w `Geo-mapa/<nazwa folderu>` w folderze domowym i otwiera edytor. Tak samo dokładasz zdjęcia: jeszcze raz ten sam folder.

Program nie ma płatnego podpisu Apple, więc za pierwszym razem macOS go zablokuje. Jednorazowo wpisz w Terminalu
`xattr -dr com.apple.quarantine ` i przeciągnij tam rozpakowany folder.

## Nowe zdjęcia

Dołóż foldery do folderu zdjęć i uruchom `skanuj` z tym samym folderem mapy. Przetwarzane są tylko nowe i zmienione
pliki. Zdjęcia usunięte z folderu znikają ze strony (pusty folder wymaga `skanuj … --wyczysc`).
Po przeniesieniu całego folderu zdjęć dodaj `--nowe-zrodlo`. Ręczne pozycje i kolory zostają, także po przeniesieniu pliku
i po ponownym eksporcie z Lightrooma pod tą samą nazwą.

## Wspólna mapa

Kilka osób może pracować nad jedną mapą. Dane i zmniejszone zdjęcia leżą w prywatnym wiadrze Google Cloud Storage,
a oryginały zostają u osoby, która je dodała.

1. Załóż wiadro bez dostępu publicznego, z włączonym wersjonowaniem (historia zmian).
2. Komputer z mapą: `geo-mapa wspolna <wiadro> <folder-mapy>`.
3. Każdy następny: `geo-mapa wspolna <wiadro>`. Pobiera zdjęcia, pozycje, opisy i ustawienia do `~/Geo-mapa/Wspolna`.

Dostęp daje plik `dostep.json` obok programu albo w `~/Geo-mapa/dostep/`: klucz konta technicznego z rolą
`roles/storage.objectUser` tylko na tym wiadrze i polem `wiadro` z jego nazwą. Żeby mógł też wysyłać stronę, dostaje własną
rolę z uprawnieniami `firebasehosting.sites.get` i `firebasehosting.sites.update`; wtedy Node.js nie jest potrzebny. Nowy komputer z takim plikiem sam dołącza
do mapy. Bez pliku program używa `gcloud auth login`. Pliku nie wolno udostępniać ani dodawać do repozytorium. Edytor synchronizuje się po każdej zmianie
i co 20 sekund. Ten sam plik dodany przez dwie osoby trafia na mapę raz, podobne zdjęcia pokazuje „Możliwe powtórki”.
Gdy obie osoby zmienią to samo pole tego samego zdjęcia, zostaje późniejsza zmiana. Zniknięcie pliku z dysku niczego
nie usuwa ze wspólnej mapy, robi to dopiero „Usuń zdjęcie z mapy” albo kosz przy folderze i można to cofnąć w „Usunięte”.
„Usuń na zawsze” kasuje zdjęcie z kosza razem z opisem i wszystkimi wersjami kopii w wiadrze. Google może je jeszcze
trzymać przez czas ustawiony w wiadrze jako „soft delete” (domyślnie 7 dni), a dawny spis z opisem zostaje w historii
zmian `mapa.json`. Na mapie zostaje tylko skrót zdjęcia, żeby nie wróciło przy dodaniu folderu. Od tej chwili wszyscy potrzebują v2027.7 lub nowszej: starsza poprosi o aktualizację.

## Zamazywanie twarzy i tablic

„Zamazuj twarze i tablice na wszystkich zdjęciach” w menu edytora działa na całej wspólnej mapie, także na zdjęciach
dodanych później. Wykrywanie działa na komputerze, zdjęcia nie są nigdzie wysyłane. Zdjęcie, które ma być zamazane,
a nie zostało jeszcze sprawdzone, nie trafia na stronę klienta.

Przycisk „Zamazywanie i podgląd” przy zdjęciu otwiera duże okno: przeciągnięcie zaznacza miejsce, kliknięcie ramki
ją zdejmuje, a „Podgląd” pokazuje to, co zobaczy klient. Każde zdjęcie można też zamazywać albo nie, niezależnie
od ustawienia dla wszystkich.

- Program może coś przeoczyć albo zamazać niepotrzebnie. Przed wysłaniem strony warto użyć „Przejrzyj zdjęcia”.
- Wersje bez zamazania zostają na komputerach i w prywatnym wiadrze wspólnej mapy, na stronie ich nie ma.
- Zdjęcie wysłane wcześniej bez zamazania może zostać w pamięci przeglądarki klienta do tygodnia.
- Zdjęcie ponownie wyeksportowane, więc o innej treści, jest sprawdzane od nowa i traci ręczne poprawki.

Modele i ich licencje: [modele/README.md](modele/README.md).

## Strona w internecie

1. W [konsoli Firebase](https://console.firebase.google.com) dodaj Firebase do projektu Google, w którym jest klucz map.
2. Raz zaloguj się: `npx firebase-tools@16 login` (potrzebny Node.js 22 lub nowszy).
3. Wpisz identyfikator projektu w `ustawienia.json` jako `projekt_firebase`, a do dozwolonych witryn klucza dodaj
   `https://<projekt>.web.app` i `https://<projekt>.web.app/*`.
4. `geo-mapa wyslij <folder-mapy>` – pokazuje liczbę zdjęć i pyta, zanim cokolwiek wyśle. Tak samo wysyłasz zmiany.

Strona jest publiczna. Wysyłane są tylko zdjęcia z pozycją, zmniejszone i bez EXIF.

## Klucz Google

Bez klucza mapa jest przyciemniona i ma napis „For development purposes only”. Klucz (Maps JavaScript API) wpisz
w `ustawienia.json` jako `klucz_google` i uruchom `buduj`. Klucz widać w kodzie strony, więc w Google Cloud ogranicz
go do adresu strony i `http://localhost:47400/*` oraz do samego Maps JavaScript API.

## GPS z Lightrooma

Przy eksporcie: Metadane › Wszystkie metadane, „Usuń informacje o położeniu” odznaczone.
Obsługiwane pliki: JPG, PNG, WebP.
