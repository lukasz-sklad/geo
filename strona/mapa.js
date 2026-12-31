"use strict";
// Nazwy folderów i plików trafiają na stronę wyłącznie przez textContent, nigdy przez innerHTML.

const D = window.DANE;
const $ = (id) => document.getElementById(id);
const porownaj = new Intl.Collator("pl", { numeric: true }).compare;
// Bez rozszerzenia, żeby „Doniczki.jpg” było przed „Doniczki-2.jpg”.
const porownajNazwy = (a, b) => porownaj(a.nazwa.replace(/\.\w+$/, ""), b.nazwa.replace(/\.\w+$/, ""));
const grupaZdjecia = (z) => `${z.kat}/${z.pod}`;

let mapa, klaster;
let pinezki = new Map(); // "grupa|lat|lng" -> { marker, grupa, zdjecia }
const ukryte = new Set();
const rozwiniete = new Set();
const wybrane = new Set(); // edytor: zdjęcia czekające na kliknięcie w mapę
let ostatnioWybrane = null;
let otwarte = null; // { zdjecia, i }

function el(nazwa, wlasciwosci = {}, ...dzieci) {
  const e = Object.assign(document.createElement(nazwa), wlasciwosci);
  e.append(...dzieci);
  return e;
}

function pinezkaSvg(kolor) {
  return `<svg xmlns="http://www.w3.org/2000/svg" width="30" height="40" viewBox="0 0 30 40"><path d="M15 1C7 1 1 7 1 15c0 10 14 24 14 24s14-14 14-24C29 7 23 1 15 1z" fill="${kolor}" stroke="#fff" stroke-width="2"/><circle cx="15" cy="15" r="5" fill="#fff"/></svg>`;
}
const kolorGrupy = (g) => (/^#[0-9a-f]{6}$/i.test(D.kolory[g]) ? D.kolory[g] : "#666666");
const ikonaUrl = (g) => "data:image/svg+xml," + encodeURIComponent(pinezkaSvg(kolorGrupy(g)));

function komunikat(tekst) {
  $("komunikat").textContent = tekst;
  $("komunikat").hidden = !tekst;
}

/** Przy starcie może być kilka komunikatów naraz, więc następny nie zastępuje poprzedniego. */
function dopisz(tekst) {
  komunikat([$("komunikat").textContent, tekst].filter(Boolean).join("\n\n"));
}

// ---- Panel -------------------------------------------------------------------------------------

/** Adres zdjęcia takiego, jakie widzi klient. W edytorze zamazane kopie leżą osobno. */
const plikZdjecia = (z, rozmiar) => `${D.edycja && z.obraz ? "zamazane/" : ""}${rozmiar}/${z.obraz ?? z.id}.jpg`;

function miniatura(z, klik) {
  const img = el("img", { src: plikZdjecia(z, "miniatury"), loading: "lazy", alt: z.nazwa });
  const b = el("button", { type: "button", className: "mini", title: z.nazwa }, img);
  b.addEventListener("click", klik);
  return b;
}

function przelacznik(grupy, nazwa, ikona) {
  const pole = el("input", { type: "checkbox" });
  const widoczne = grupy.filter((g) => !ukryte.has(g)).length;
  pole.checked = widoczne > 0;
  pole.indeterminate = widoczne > 0 && widoczne < grupy.length;
  pole.addEventListener("change", () => {
    for (const g of grupy) pole.checked ? ukryte.delete(g) : ukryte.add(g);
    rysujPanel();
    pokazWidoczne();
  });
  const l = el("label", {}, pole);
  if (ikona) {
    const p = el("span");
    p.innerHTML = pinezkaSvg(kolorGrupy(grupy[0])); // stały SVG, kolor sprawdzony wyrażeniem
    l.append(p.firstChild);
  }
  l.append(nazwa);
  return l;
}

/** Edytor: usuwa z mapy cały folder razem z podfolderami. Listę liczymy dopiero po kliknięciu, bo zdjęć mogą być tysiące. */
function koszFolderu(nazwa, wybierz) {
  if (!D.edycja) return [];
  const b = el("button", { type: "button", className: "kosz", title: "Usuń cały folder z mapy" });
  b.innerHTML = KOSZ; // stały SVG
  b.setAttribute("aria-label", `Usuń z mapy cały folder ${nazwa}`);
  b.addEventListener("click", () => {
    const zdjecia = wybierz();
    const pytanie = `Usunąć z mapy cały folder „${nazwa}”? Zdjęć: ${zdjecia.length}. Pliki na dysku zostaną, a folder przywrócisz w „Usunięte”.`;
    if (confirm(pytanie)) usun(zdjecia.map((z) => z.id), true);
  });
  return [b];
}
const KOSZ = `<svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" aria-hidden="true"><path d="M4 7h16M10 4h4M6 7l1 13h10l1-13M10 11v5M14 11v5"/></svg>`;

const nazwaFolderu = (z) => (z.pod ? `${z.kat} / ${z.pod}` : z.kat);
const wFolderze = (z, folder) => `${nazwaFolderu(z)} / `.startsWith(`${folder} / `);

function wierszGrupy(g, nazwa, wszystkie, klasa) {
  const zdjecia = wszystkie.filter((z) => z.lat != null);
  const ile = zdjecia.length === wszystkie.length ? `${zdjecia.length}` : `${zdjecia.length} z ${wszystkie.length}`;
  const b = el("button", { type: "button", className: "rozwin", textContent: ile });
  b.setAttribute("aria-label", `${nazwa}: pokaż zdjęcia na mapie (${ile})`);
  b.setAttribute("aria-expanded", rozwiniete.has(g));
  b.addEventListener("click", () => {
    rozwiniete.has(g) ? rozwiniete.delete(g) : rozwiniete.add(g);
    rysujPanel();
  });
  const { kat, pod } = wszystkie[0];
  // „Pozostałe” to zdjęcia leżące wprost w kategorii, więc bez jej podfolderów.
  const koszWiersza = pod
    ? koszFolderu(`${kat} / ${pod}`, () => D.zdjecia.filter((z) => wFolderze(z, `${kat} / ${pod}`)))
    : koszFolderu(klasa === "pod" ? `${kat} / ${nazwa}` : kat, () => wszystkie);
  const w = [el("div", { className: `wiersz ${klasa}` }, przelacznik([g], nazwa, true), b, ...koszWiersza)];
  if (rozwiniete.has(g)) {
    w.push(
      zdjecia.length
        ? el("div", { className: "siatka" }, ...zdjecia.map((z) => miniatura(z, () => pokazNaMapie(z))))
        : el("p", { className: "pusto", textContent: "Żadne zdjęcie nie ma jeszcze pozycji. Ustawisz je niżej." }),
    );
  }
  return w;
}

function rysujPanel() {
  const drzewo = new Map();
  // W edytorze widać wszystkie foldery, także te bez żadnej pozycji. Publiczna strona ma tylko zdjęcia z pozycją.
  for (const z of D.zdjecia) {
    if (!drzewo.has(z.kat)) drzewo.set(z.kat, new Map());
    const pod = drzewo.get(z.kat);
    if (!pod.has(z.pod)) pod.set(z.pod, []);
    pod.get(z.pod).push(z);
  }
  const bloki = [...drzewo.keys()].sort(porownaj).map((kat) => {
    const pod = drzewo.get(kat);
    const nazwy = [...pod.keys()].sort(porownaj);
    const blok = el("div", { className: "kategoria" });
    if (nazwy.length === 1 && nazwy[0] === "") {
      blok.append(...wierszGrupy(`${kat}/`, kat, pod.get(""), "glowna"));
    } else {
      const grupy = nazwy.map((n) => `${kat}/${n}`);
      blok.append(el("div", { className: "wiersz glowna" }, przelacznik(grupy, kat, false), ...koszFolderu(kat, () => [...pod.values()].flat())));
      for (const n of nazwy) blok.append(...wierszGrupy(`${kat}/${n}`, n || "Pozostałe", pod.get(n), "pod"));
    }
    return blok;
  });
  $("kategorie").replaceChildren(...bloki);
  if (D.edycja) rysujBezPozycji();
}

// ---- Mapa --------------------------------------------------------------------------------------

/** Zdjęcia z tego samego miejsca i grupy to jedna pinezka, inaczej zasłaniałyby się nawzajem. */
function rysujPinezki() {
  for (const p of pinezki.values()) p.marker.setMap(null);
  pinezki = new Map();
  for (const z of D.zdjecia) {
    if (z.lat == null) continue;
    const klucz = `${grupaZdjecia(z)}|${z.lat}|${z.lng}`;
    if (!pinezki.has(klucz)) pinezki.set(klucz, { grupa: grupaZdjecia(z), zdjecia: [] });
    pinezki.get(klucz).zdjecia.push(z);
  }
  for (const p of pinezki.values()) {
    const z = p.zdjecia[0];
    p.marker = new google.maps.Marker({
      position: { lat: z.lat, lng: z.lng },
      icon: { url: ikonaUrl(p.grupa), scaledSize: new google.maps.Size(30, 40), anchor: new google.maps.Point(15, 39) },
      title: p.zdjecia.length > 1 ? `${z.nazwa} i ${p.zdjecia.length - 1} więcej` : z.nazwa,
      draggable: D.edycja,
    });
    p.marker.addListener("click", () => otworz(p.zdjecia[0]));
    p.marker.addListener("dragend", (e) => zapisz(p.zdjecia, { lat: e.latLng.lat(), lng: e.latLng.lng() }));
  }
  pokazWidoczne();
}

function pokazWidoczne() {
  if (!mapa) return;
  klaster.clearMarkers(true);
  klaster.addMarkers([...pinezki.values()].filter((p) => !ukryte.has(p.grupa)).map((p) => p.marker));
}

function dopasujWidok() {
  const b = new google.maps.LatLngBounds();
  for (const p of pinezki.values()) b.extend(p.marker.getPosition());
  if (b.isEmpty()) return;
  mapa.fitBounds(b, 60);
  google.maps.event.addListenerOnce(mapa, "idle", () => mapa.getZoom() > 18 && mapa.setZoom(18));
}

function pokazNaMapie(z) {
  const g = grupaZdjecia(z);
  if (ukryte.delete(g)) {
    rysujPanel();
    pokazWidoczne();
  }
  otworz(z);
  if (!mapa) return;
  mapa.setZoom(Math.max(mapa.getZoom(), 18));
}

// ---- Karta zdjęcia -----------------------------------------------------------------------------

/** Strzałki przechodzą przez wszystkie zdjęcia z tego samego folderu, które są na mapie. */
function otworz(z) {
  const zdjecia = D.zdjecia.filter((x) => x.lat != null && grupaZdjecia(x) === grupaZdjecia(z));
  const i = zdjecia.indexOf(z);
  odlozPola();
  otwarte = { zdjecia, i };
  $("foto").alt = z.nazwa;
  pokazFoto(z);
  $("nazwa").textContent = z.nazwa;
  $("tekst").textContent = z.tekst;
  $("tekst").hidden = D.edycja || !z.tekst;
  $("edycja").hidden = !D.edycja;
  if (D.edycja) {
    const { nazwa, tekst } = z.szkic ?? zapisanyOpis(z);
    $("e-nazwa").value = nazwa;
    $("e-nazwa").placeholder = z.plik;
    $("e-tekst").value = tekst;
    pokazStanOpisu(z, "");
  }
  $("kat").textContent = nazwaFolderu(z);
  $("wsp").textContent = `${z.lat.toFixed(6)}, ${z.lng.toFixed(6)}`;
  $("google").href = `https://www.google.com/maps/search/?api=1&query=${z.lat},${z.lng}`;
  $("cofnij").hidden = !z.reczna;
  $("usun").hidden = !D.edycja;
  $("strzalki").hidden = zdjecia.length < 2;
  $("ktore").textContent = `${i + 1} z ${zdjecia.length}`;
  $("karta").hidden = false;
  // Karta zmniejsza mapę i mogłaby zasłonić pinezkę.
  if (mapa) requestAnimationFrame(() => mapa.panTo({ lat: z.lat, lng: z.lng }));
}

function pokazFoto(z) {
  $("foto").src = $("pelne").href = plikZdjecia(z, "zdjecia");
  if (!D.edycja) return;
  $("stan-zamazania").hidden = !z.czeka && !z.obraz;
  $("stan-zamazania").textContent = z.czeka
    ? "Czeka na sprawdzenie twarzy i tablic. Klient jeszcze go nie zobaczy."
    : "Tak zobaczy je klient, z zamazaniem.";
}

function zamknij() {
  odlozPola();
  otwarte = null;
  $("karta").hidden = true;
}

function przesun(o) {
  if (!otwarte) return;
  const n = otwarte.zdjecia.length;
  otworz(otwarte.zdjecia[(otwarte.i + o + n) % n]);
}

// Wysokość karty w procentach okna. Zapamiętana w tej przeglądarce, osobno dla każdego oglądającego.
let wysokosc = null; // wybrana przez oglądającego; null: domyślna z mapa.css

function ustawWysokosc(procent, zapamietaj) {
  wysokosc = ograniczWysokosc(procent);
  if (zapamietaj) pamiec(wysokosc);
}

/** Bez zmiany wybranej wielkości, żeby wróciła, gdy okno znowu będzie większe. */
function ograniczWysokosc(procent) {
  const okno = document.documentElement.clientHeight;
  const najwiecej = Math.min(80, (100 * ($("mapa").parentElement.clientHeight - 110)) / okno); // mapa nie znika
  const p = Math.round(Math.max(20, Math.min(najwiecej, procent)) * 10) / 10;
  document.documentElement.style.setProperty("--karta", `${p}dvh`);
  $("uchwyt").setAttribute("aria-valuenow", Math.round(p));
  return p;
}

/** Przeglądarka może blokować pamięć strony; wtedy wielkość po prostu wraca do domyślnej. */
function pamiec(p) {
  try {
    if (p === undefined) return parseFloat(localStorage.getItem("wysokosc"));
    p === null ? localStorage.removeItem("wysokosc") : localStorage.setItem("wysokosc", p);
  } catch {}
}

const wysokoscKarty = () => (100 * $("karta").offsetHeight) / document.documentElement.clientHeight;

function poZmianieWysokosci() {
  if (mapa && otwarte) mapa.panTo(otwarte.zdjecia[otwarte.i]);
}

function uruchomUchwyt() {
  const u = $("uchwyt");
  let start = null;
  // Rosnąca karta wsuwa zdjęcie pod miejsce kliknięcia i przeglądarka zaczęłaby przeciągać zdjęcie.
  u.addEventListener("mousedown", (e) => e.preventDefault());
  u.addEventListener("pointerdown", (e) => {
    start = { y: e.clientY, wys: wysokoscKarty() };
    u.setPointerCapture(e.pointerId);
    u.classList.add("ciagnie");
  });
  u.addEventListener("pointermove", (e) => {
    if (start) ustawWysokosc(start.wys + (100 * (start.y - e.clientY)) / document.documentElement.clientHeight, false);
  });
  const koniec = (e) => {
    if (!start) return;
    if (wysokosc !== null) pamiec(wysokosc);
    start = null;
    u.classList.remove("ciagnie");
    poZmianieWysokosci();
  };
  u.addEventListener("pointerup", koniec);
  u.addEventListener("pointercancel", koniec);
  u.addEventListener("dblclick", () => {
    wysokosc = null;
    document.documentElement.style.removeProperty("--karta");
    u.removeAttribute("aria-valuenow");
    pamiec(null);
    poZmianieWysokosci();
  });
  u.addEventListener("keydown", (e) => {
    const o = { ArrowUp: 4, ArrowDown: -4 }[e.key];
    if (!o) return;
    e.preventDefault();
    ustawWysokosc(wysokoscKarty() + o, true);
    poZmianieWysokosci();
  });
  // Miejsce na mapę i kartę zmienia się z oknem, obrotem telefonu i rozwijaniem folderów w menu.
  new ResizeObserver(() => wysokosc !== null && ograniczWysokosc(wysokosc)).observe($("mapa").parentElement);
}

// ---- Edytor (tylko z „geo-mapa edytuj”) --------------------------------------------------------

function bezPozycji() {
  return D.zdjecia
    .filter((z) => z.lat == null)
    .sort((a, b) => porownaj(a.kat, b.kat) || porownaj(a.pod, b.pod) || porownajNazwy(a, b));
}

function rysujBezPozycji() {
  const lista = bezPozycji();
  $("usun-wybrane").hidden = !wybrane.size;
  $("bez-pozycji").hidden = lista.length === 0;
  $("ile-bez").textContent = `(${lista.length})`;
  $("podpowiedz").textContent = wybrane.size
    ? `Zaznaczone: ${wybrane.size}. Kliknij miejsce na mapie.`
    : "Zaznacz zdjęcia (Shift zaznacza zakres), a potem kliknij miejsce na mapie.";
  let folder = null;
  $("do-ustawienia").replaceChildren(
    ...lista.flatMap((z, i) => {
      const b = miniatura(z, (e) => {
        const od = lista.findIndex((x) => x.id === ostatnioWybrane);
        if (e.shiftKey && od >= 0) {
          for (const x of lista.slice(Math.min(od, i), Math.max(od, i) + 1)) wybrane.add(x.id);
        } else if (!wybrane.delete(z.id)) {
          wybrane.add(z.id);
        }
        ostatnioWybrane = z.id;
        odswiezWybor(lista);
      });
      b.setAttribute("aria-pressed", wybrane.has(z.id));
      const g = grupaZdjecia(z);
      if (g === folder) return [b];
      folder = g;
      const ile = lista.filter((x) => grupaZdjecia(x) === g).length;
      return [el("h3", { textContent: `${nazwaFolderu(z)} (${ile})` }), b];
    }),
  );
}

/** Bez przebudowy listy, żeby nie gubić przewinięcia i fokusu. */
function odswiezWybor(lista) {
  $("usun-wybrane").hidden = !wybrane.size;
  $("do-ustawienia").querySelectorAll(".mini").forEach((b, i) => b.setAttribute("aria-pressed", wybrane.has(lista[i].id)));
  $("podpowiedz").textContent = wybrane.size
    ? `Zaznaczone: ${wybrane.size}. Kliknij miejsce na mapie.`
    : "Zaznacz zdjęcia (Shift zaznacza zakres), a potem kliknij miejsce na mapie.";
}

async function zapisz(zdjecia, punkt) {
  try {
    const o = await fetch("api/pozycje", {
      method: "POST",
      headers: { "Content-Type": "application/json" },
      body: JSON.stringify({ ids: zdjecia.map((z) => z.id), ...punkt }),
    });
    if (o.status === 409) {
      komunikat("Zdjęcia zmieniły się od otwarcia edytora. Odświeżam…");
      setTimeout(przeladuj, 1500);
      return;
    }
    if (!o.ok) throw new Error(await o.text());
    const { bladStrony } = await o.json();
    if (punkt) {
      for (const z of zdjecia) {
        Object.assign(z, punkt, { reczna: true });
        wybrane.delete(z.id);
      }
      komunikat("");
    } else if (!bladStrony) {
      przeladuj(); // po cofnięciu może wrócić GPS ze zdjęcia, zna go tylko serwer
      return;
    }
    if (bladStrony) komunikat(`Zapisano, ale nie udało się przebudować strony do wysłania: ${bladStrony}`);
  } catch (e) {
    komunikat(`Nie zapisano pozycji: ${e.message}`);
  }
  zamknij();
  rysujPanel();
  rysujPinezki();
}

/** Usuwa z mapy albo przywraca. Pliki na dysku zostają. */
const usun = (ids, usun) => zmienKosz("api/usun", { ids, usun }, usun ? "usunąć" : "przywrócić");

/** Kasuje zdjęcia z kosza razem z opisem i kopiami. Oryginały na dysku zostają. */
function skasuj(ids, co) {
  const pytanie = `Usunąć na zawsze ${co}? Nie da się tego cofnąć, także przez ponowne dodanie folderu. Oryginalne pliki na dysku zostaną.`;
  if (confirm(pytanie)) zmienKosz("api/skasuj", { ids }, "usunąć na zawsze");
}

async function zmienKosz(adres, tresc, czynnosc) {
  const { ids, usun } = tresc;
  try {
    await kolejkaOpisow; // opis wpisany tuż przed kliknięciem ma się jeszcze zapisać
    await zapisaneZamazania();
    if (D.zdjecia.some((z) => z.szkic && ids.includes(z.id))) throw new Error("jest niezapisany opis. Zapisz go ponownie");
    const o = await fetch(adres, {
      method: "POST",
      headers: { "Content-Type": "application/json" },
      body: JSON.stringify(tresc),
    });
    if (!o.ok && o.status !== 409) throw new Error(await o.text());
    if (o.status === 409) {
      komunikat("Zdjęcia zmieniły się od otwarcia edytora, nic nie zmieniono. Odświeżam, spróbuj jeszcze raz…");
      setTimeout(przeladuj, 2500);
      return;
    }
    // Inne otwarte zdjęcie zostaje, bo w jego polach może być jeszcze niezapisany tekst.
    if (usun && otwarte && ids.includes(otwarte.zdjecia[otwarte.i].id)) zamknij();
    const { bladStrony } = await o.json();
    if (bladStrony) {
      try {
        sessionStorage.setItem("ostrzezenie", `Zapisano, ale nie udało się przebudować strony do wysłania: ${bladStrony}`);
      } catch {}
    }
    przeladuj();
  } catch (e) {
    komunikat(`Nie udało się ${czynnosc} ${ids.length > 1 ? "zdjęć" : "zdjęcia"}: ${e.message}`);
  }
}

function rysujPowtorkiIUsuniete() {
  const poId = new Map(D.zdjecia.map((z) => [z.id, z]));
  const opisana = (z, klik) => {
    const m = miniatura(z, klik);
    m.title = z.sciezka ?? z.nazwa;
    return m;
  };
  $("powtorki").hidden = !D.powtorki.length;
  $("ile-powtorek").textContent = `(${D.powtorki.length})`;
  $("pary").replaceChildren(
    ...D.powtorki.map((para) => el("div", { className: "para" }, ...para.map((id) => opisana(poId.get(id), () => usun([id], true))))),
  );
  $("usuniete").hidden = !D.usuniete.length;
  $("ile-usunietych").textContent = `(${D.usuniete.length})`;
  // Także foldery nadrzędne, żeby jednym kliknięciem cofnąć usunięcie całej kategorii.
  const foldery = new Map(); // folder → [zdjęcia razem z podfolderami, zdjęcia wprost w nim]
  for (const z of [...D.usuniete].sort((a, b) => porownaj(a.nazwa, b.nazwa))) {
    const czesci = nazwaFolderu(z).split(" / ");
    for (let i = 1; i <= czesci.length; i++) {
      const folder = czesci.slice(0, i).join(" / ");
      if (!foldery.has(folder)) foldery.set(folder, [[], []]);
      foldery.get(folder)[0].push(z);
      if (i === czesci.length) foldery.get(folder)[1].push(z);
    }
  }
  // Nadrzędny z jednym podfolderem i bez własnych zdjęć tylko by go powtarzał.
  const zbedny = (folder) =>
    !foldery.get(folder)[1].length && [...foldery].some(([f, [r]]) => f.startsWith(`${folder} / `) && r.length === foldery.get(folder)[0].length);
  $("lista-usunietych").replaceChildren(
    ...[...foldery.keys()].filter((f) => !zbedny(f)).sort(porownaj).flatMap((nazwa) => {
      const [zdjecia, wlasne] = foldery.get(nazwa);
      const b = el("button", { type: "button", className: "przycisk", textContent: "Przywróć folder" });
      b.setAttribute("aria-label", `Przywróć na mapę cały folder ${nazwa}`);
      b.addEventListener("click", () => usun(zdjecia.map((z) => z.id), false));
      const k = el("button", { type: "button", className: "przycisk", textContent: "Usuń na zawsze" });
      k.setAttribute("aria-label", `Usuń na zawsze folder ${nazwa}`);
      k.addEventListener("click", () => skasuj(zdjecia.map((z) => z.id), `folder „${nazwa}” (zdjęć: ${zdjecia.length})`));
      const wKoszu = (z) => {
        const x = el("button", { type: "button", className: "skasuj", title: "Usuń na zawsze", textContent: "×" });
        x.setAttribute("aria-label", `Usuń na zawsze zdjęcie ${z.nazwa}`);
        x.addEventListener("click", () => skasuj([z.id], `zdjęcie ${z.nazwa}`));
        return el("div", { className: "w-koszu" }, opisana(z, () => usun([z.id], false)), x);
      };
      return [
        el("div", { className: "usuniety" }, el("h3", { textContent: `${nazwa} (${zdjecia.length})` }), b, k),
        el("div", { className: "siatka" }, ...wlasne.map(wKoszu)),
      ];
    }),
  );
}

let przygotowuje = false;
let napisSerwera; // nowy napis pokazujemy raz, żeby stary nie zakrył wyniku ostatniej próby

async function wyslijStrone() {
  const zapytaj = async (adres, tresc) => {
    const o = await fetch(adres, { method: "POST", headers: { "Content-Type": "application/json" }, body: JSON.stringify(tresc) });
    if (!o.ok) throw new Error(await o.text());
    return o.json();
  };
  przygotowuje = true;
  $("wyslij").disabled = true;
  $("wysylka-stan").textContent = "Przygotowuję stronę…";
  let napis = "Nic nie wysłano.";
  const wszystkoZapisane = async () => {
    await kolejkaOpisow;
    await zapisaneZamazania();
    if (D.zdjecia.some((z) => z.szkic)) throw new Error("najpierw zapisz opis zdjęcia, który się nie zapisał");
    if (bladZamazania) {
      const blad = bladZamazania;
      bladZamazania = ""; // następne kliknięcie wysyła mimo to
      throw new Error(`${blad}. Sprawdź to zdjęcie`);
    }
  };
  try {
    await wszystkoZapisane();
    const { ile, adres, znak } = await zapytaj("api/przygotuj", {});
    const pytanie = ile ? `Zdjęć: ${ile}. Każdy zobaczy je pod ${adres}. Wysłać?` : `Na mapie nie ma zdjęć. Wysłać pustą stronę pod ${adres}?`;
    if (confirm(pytanie)) {
      await wszystkoZapisane(); // ramka dodana w trakcie przygotowania: serwer musi o niej wiedzieć, żeby zapytać jeszcze raz
      await zapytaj("api/wyslij", { znak });
      napis = "";
      napisSerwera = undefined;
    }
  } catch (e) {
    napis = `Nie wysłano: ${e.message}`;
  }
  przygotowuje = false;
  $("wyslij").disabled = false;
  $("wysylka-stan").textContent = napis;
  if (!napis) sprawdzSynchro();
}

async function sprawdzSynchro() {
  let stan;
  try {
    stan = await (await fetch("api/synchro")).json();
  } catch {
    stan = { blad: "edytor został zamknięty", zmiany: D.zmiany };
  }
  $("synchro").hidden = false;
  $("synchro").classList.toggle("blad", !!stan.blad);
  $("synchro-stan").textContent = stan.blad
    ? `Wspólna mapa: ${stan.blad}. Zmiany z tego komputera czekają na wysłanie.`
    : "Wspólna mapa: połączono.";
  $("nowe-zmiany").hidden = stan.zmiany === D.zmiany;
  if (stan.wysylka && !przygotowuje) {
    $("wyslij").disabled = stan.wysylka.trwa;
    if (stan.wysylka.napis !== napisSerwera) $("wysylka-stan").textContent = napisSerwera = stan.wysylka.napis;
  }
}

const zapisanyOpis = (z) => ({ nazwa: z.nazwa === z.plik ? "" : z.nazwa, tekst: z.tekst });
const tenSam = (a, b) => a.nazwa === b.nazwa && a.tekst === b.tekst;
function opisZPol() {
  const nazwa = $("e-nazwa").value.trim();
  const { plik } = otwarte.zdjecia[otwarte.i];
  return { nazwa: nazwa === plik ? "" : nazwa, tekst: $("e-tekst").value.trim() }; // jak w zapisanyOpis()
}

/** `z.szkic` to opis, którego serwer jeszcze nie potwierdził: w trakcie zapisu albo po błędzie. */
function pokazStanOpisu(z, wynik) {
  $("zapisano").textContent = z.szkic ? (z.szkic.blad ?? "Zapisuję…") : wynik;
  $("ponow").hidden = !z.szkic?.blad;
}

let kolejkaOpisow = Promise.resolve(); // po kolei, żeby starszy zapis nie dotarł po nowszym

/** Zapis po wyjściu z pola. Zdjęcie zapamiętane od razu, bo wyjście bywa kliknięciem w następne. */
function zapiszOpis() {
  if (!otwarte) return;
  const z = otwarte.zdjecia[otwarte.i];
  const szkic = opisZPol();
  z.szkic = szkic;
  zachowajSzkice();
  pokazStanOpisu(z);
  kolejkaOpisow = kolejkaOpisow.then(() => wyslijOpis(z, szkic));
}

async function wyslijOpis(z, szkic) {
  if (z.szkic !== szkic) return; // w kolejce czeka już nowsza wersja
  let wynik = "Zapisano";
  try {
    const o = await fetch("api/opis", {
      method: "POST",
      headers: { "Content-Type": "application/json" },
      body: JSON.stringify({ id: z.id, nazwa: szkic.nazwa, tekst: szkic.tekst }),
    });
    if (o.status === 409) {
      szkic.blad = "Zdjęcie zmieniło się od otwarcia edytora.";
      komunikat("Zdjęcia zmieniły się od otwarcia edytora. Odświeżam…");
      setTimeout(przeladuj, 1500);
      return;
    }
    if (!o.ok) throw new Error(await o.text());
    const { bladStrony } = await o.json();
    if (bladStrony) wynik = `Zapisano, ale nie udało się przebudować strony do wysłania: ${bladStrony}`;
    Object.assign(z, { nazwa: szkic.nazwa || z.plik, tekst: szkic.tekst });
    if (z.szkic === szkic) delete z.szkic;
    zachowajSzkice();
  } catch (e) {
    szkic.blad = `Nie zapisano: ${e.message}`;
    komunikat(`Nie zapisano opisu zdjęcia ${z.plik}: ${e.message}`);
  }
  if (otwarte?.zdjecia[otwarte.i] !== z) return;
  $("nazwa").textContent = z.nazwa;
  pokazStanOpisu(z, wynik);
}

/** Przed zamknięciem karty bez wyjścia z pola, np. przez odpowiedź serwera w trakcie pisania. */
function odlozPola() {
  if (!D.edycja || !otwarte) return;
  const z = otwarte.zdjecia[otwarte.i];
  const pola = opisZPol();
  if (tenSam(pola, z.szkic ?? zapisanyOpis(z))) return;
  z.szkic = { ...pola, blad: NIEZAPISANY };
  zachowajSzkice();
  dopisz(`Opis zdjęcia ${z.plik} nie jest jeszcze zapisany. Otwórz to zdjęcie i zapisz go.`);
}
const NIEZAPISANY = "Ten opis nie jest jeszcze zapisany. Sprawdź go i zapisz.";

let zgubione = []; // niezapisane opisy zdjęć, których nie ma na mapie

/**
 * Jedyna kopia wszystkich niezapisanych opisów, która przetrwa odświeżenie, razem z tekstem jeszcze w polach.
 * Opis znika z niej dopiero po zapisie na serwerze albo odrzuceniu. Zwraca false, gdy przeglądarka jej nie przyjęła.
 */
function zachowajSzkice() {
  const teraz = otwarte?.zdjecia[otwarte.i];
  const szkice = zgubione.map((s) => ({ ...s, zgubiony: true }));
  for (const z of D.zdjecia) {
    const opis = z === teraz ? opisZPol() : z.szkic;
    if (opis && (z.szkic || !tenSam(opis, zapisanyOpis(z)))) {
      szkice.push({ id: z.id, sciezka: z.sciezka, nazwa: opis.nazwa, tekst: opis.tekst });
    }
  }
  try {
    szkice.length ? sessionStorage.setItem("szkice", JSON.stringify(szkice)) : sessionStorage.removeItem("szkice");
    return true;
  } catch {
    return !szkice.length;
  }
}

/** Odświeża dane z serwera, a niezapisane opisy przenosi przez odświeżenie. */
async function przeladuj() {
  await zapisaneZamazania();
  if (bladZamazania) {
    try {
      sessionStorage.setItem("ostrzezenie", bladZamazania);
    } catch {}
  }
  if (zachowajSzkice()) location.reload();
  else komunikat("Nie zapisano opisu. Skopiuj go, a potem odśwież stronę.");
}

/**
 * Po ponownym skanie zdjęcie może mieć nowe id, wtedy poznajemy je po miejscu w folderach.
 * Opis zdjęcia, którego nie ma na mapie, czeka w menu, aż zdjęcie wróci albo ktoś go odrzuci.
 */
function przywrocSzkice() {
  let szkice = [];
  try {
    szkice = JSON.parse(sessionStorage.getItem("szkice")) ?? [];
  } catch {}
  let pierwsze = null;
  let ubylo = false;
  for (const { zgubiony, ...szkic } of szkice) {
    const { id, sciezka, nazwa, tekst } = szkic;
    const z = D.zdjecia.find((x) => x.id === id) ?? D.zdjecia.find((x) => x.sciezka === sciezka);
    if (z && tenSam(szkic, zapisanyOpis(z))) continue; // serwer zdążył go zapisać przed odświeżeniem
    if (z?.lat == null || z.szkic) {
      zgubione.push(szkic);
      ubylo ||= !zgubiony;
      continue;
    }
    z.szkic = { nazwa, tekst, blad: NIEZAPISANY };
    pierwsze ??= z;
  }
  if (pierwsze) otworz(pierwsze);
  zachowajSzkice();
  rysujZgubione();
  if (ubylo) komunikat("Zdjęcia z niezapisanym opisem nie ma już na mapie. Opis czeka na górze menu.");
}

function rysujZgubione() {
  $("zgubione").hidden = !zgubione.length;
  $("lista-zgubionych").replaceChildren(
    ...zgubione.map((szkic) => {
      const b = el("button", { type: "button", className: "przycisk", textContent: "Odrzuć opis" });
      b.setAttribute("aria-label", `Odrzuć niezapisany opis zdjęcia ${szkic.sciezka}`);
      b.addEventListener("click", () => {
        if (!confirm(`Odrzucić niezapisany opis zdjęcia ${szkic.sciezka}? Nie da się go odzyskać.`)) return;
        const poprzednie = zgubione;
        zgubione = zgubione.filter((s) => s !== szkic);
        if (zachowajSzkice()) return rysujZgubione();
        zgubione = poprzednie;
        komunikat("Nie udało się odrzucić opisu. Spróbuj jeszcze raz.");
      });
      return el(
        "div",
        { className: "zgubiony" },
        el("h3", { textContent: szkic.sciezka }),
        el("p", { textContent: [szkic.nazwa, szkic.tekst].filter(Boolean).join("\n") }),
        b,
      );
    }),
  );
}

// ---- Zamazywanie -------------------------------------------------------------------------------

let okno = null; // { zdjecia, i }
let kolejkaZamazan = Promise.resolve();
let czekaZamazan = 0; // zapisy, na które serwer jeszcze nie odpowiedział
let bladZamazania = ""; // z ostatniej serii zapisów, żeby następny udany go nie zakrył

/** Czeka też na zapisy dodane w trakcie czekania. */
async function zapisaneZamazania() {
  while (czekaZamazan) await kolejkaZamazan;
}

async function wyslijJson(adres, tresc) {
  const o = await fetch(adres, { method: "POST", headers: { "Content-Type": "application/json" }, body: JSON.stringify(tresc) });
  if (!o.ok) throw new Error(await o.text());
  return o.json();
}

function otworzOkno(zdjecia, i) {
  if (!zdjecia.length) return;
  okno = { zdjecia, i };
  $("okno-podglad").checked = false;
  if (!$("okno").open) $("okno").showModal();
  $("okno-stan").textContent = "";
  rysujOkno();
}

const wOknie = () => okno.zdjecia[okno.i];

function rysujOkno() {
  const z = wOknie();
  const podglad = $("okno-podglad").checked;
  $("okno-nazwa").textContent = `${nazwaFolderu(z)}: ${z.nazwa}`;
  $("okno-ktore").textContent = `${okno.i + 1} z ${okno.zdjecia.length}`;
  $("okno-poprz").disabled = $("okno-nast").disabled = okno.zdjecia.length < 2;
  $("okno-tryb").value = z.tryb;
  const adres = podglad ? plikZdjecia(z, "zdjecia") : `zdjecia/${z.id}.jpg`;
  if ($("okno-foto").getAttribute("src") !== adres) $("okno-foto").src = adres;
  $("okno-foto").alt = z.nazwa;
  $("plotno").classList.toggle("rysuje", !podglad);
  $("okno-pomoc").style.visibility = podglad ? "hidden" : "visible"; // bez przesuwania zdjęcia
  $("pola").replaceChildren(...(podglad ? [] : (z.pola ?? []).map((p) => ramka(p, () => zmienZamazanie(z, { usun: [p] })))));
  if (podglad && z.czeka) $("okno-stan").textContent = "To zdjęcie czeka na sprawdzenie, klient jeszcze go nie zobaczy.";
}

/** Cała ramka jest przyciskiem, bo osobny krzyżyk zasłaniałby małe twarze. */
function ramka(p, usunPole) {
  const r = el("button", { type: "button", className: "pole", title: "Kliknij, żeby tego nie zamazywać" });
  r.setAttribute("aria-label", "Nie zamazuj tego miejsca");
  Object.assign(r.style, { left: `${p.x / 100}%`, top: `${p.y / 100}%`, width: `${p.w / 100}%`, height: `${p.h / 100}%` });
  if (usunPole) r.addEventListener("click", usunPole);
  return r;
}

/** Całe zdjęcie w oknie, także powiększone, bo na małym trudno trafić w tablicę. */
function dopasujPlotno() {
  const { naturalWidth: w, naturalHeight: h } = $("okno-foto");
  if (!w) return;
  const skala = Math.min($("scena").clientWidth / w, $("scena").clientHeight / h, 2);
  Object.assign($("okno-foto").style, { width: `${w * skala}px`, height: `${h * skala}px` });
}

const tePola = (a, b) => a.x === b.x && a.y === b.y && a.w === b.w && a.h === b.h;

/** Stan potwierdzony przez serwer i na nim zmiany, które jeszcze do niego idą. */
function przeliczZamazanie(z) {
  Object.assign(z, z.potwierdzone);
  for (const { dodaj, usun, tryb } of z.wDrodze) {
    if (usun) z.pola = (z.pola ?? []).filter((p) => !usun.some((u) => tePola(u, p)));
    if (dodaj) {
      z.pola = [...(z.pola ?? []), ...dodaj];
      if (z.tryb === "nie" || (z.tryb === "ogolny" && !D.zamazuj)) z.tryb = "tak"; // tak samo robi serwer
    }
    z.tryb = tryb ?? z.tryb;
  }
}

/**
 * Wysyła samą zmianę, a nie całą listę pól, bo program albo druga osoba mogli w międzyczasie zaznaczyć coś jeszcze.
 * Po kolei, żeby szybkie poprawki się nie wyprzedziły. Działa też po zamknięciu okna.
 */
function zmienZamazanie(z, zmiana) {
  z.potwierdzone ??= { pola: z.pola, tryb: z.tryb, obraz: z.obraz, czeka: z.czeka };
  z.wDrodze ??= [];
  z.wDrodze.push(zmiana);
  if (!czekaZamazan) bladZamazania = "";
  czekaZamazan++;
  $("okno-stan").textContent = zmiana.szukaj ? "Szukam twarzy i tablic…" : "Zapisuję…";
  przeliczZamazanie(z);
  if (okno) rysujOkno();
  kolejkaZamazan = kolejkaZamazan.then(async () => {
    let wynik;
    try {
      const { bladStrony, znalezione, obraz, ...reszta } = await wyslijJson("api/zamaz", { id: z.id, ...zmiana });
      z.potwierdzone = { ...reszta, obraz: obraz ?? undefined };
      if (zmiana.szukaj) wynik = znalezione ? `Zaznaczone nowe miejsca: ${znalezione}.` : "Nie znalazłem nic nowego.";
      else wynik = znalezione ? `Zapisano. Program zaznaczył też znalezione miejsca: ${znalezione}.` : "Zapisano";
      if (bladStrony) bladZamazania = `Zapisano, ale nie udało się przebudować strony do wysłania: ${bladStrony}`;
    } catch (e) {
      bladZamazania = `Nie zapisano zamazywania zdjęcia ${z.nazwa}: ${e.message}`;
      if (!okno) dopisz(bladZamazania);
    }
    z.wDrodze = z.wDrodze.filter((x) => x !== zmiana);
    czekaZamazan--;
    przeliczZamazanie(z);
    $("okno-stan").textContent = bladZamazania || (czekaZamazan ? "Zapisuję…" : wynik);
    if (okno) rysujOkno();
  });
  return kolejkaZamazan;
}

async function szukaj() {
  $("okno-szukaj").disabled = true;
  await zmienZamazanie(wOknie(), { szukaj: true });
  $("okno-szukaj").disabled = false;
}

function przesunOkno(o) {
  const n = okno.zdjecia.length;
  okno.i = (okno.i + o + n) % n;
  $("okno-stan").textContent = "";
  rysujOkno();
}

function uruchomRysowanie() {
  const plotno = $("plotno");
  let start = null;
  const punkt = (e) => {
    const r = plotno.getBoundingClientRect();
    const d = (a, b) => Math.round(Math.max(0, Math.min(1, a / b)) * 10000);
    return [d(e.clientX - r.left, r.width), d(e.clientY - r.top, r.height)];
  };
  const pole = ([x1, y1], [x2, y2]) => ({ x: Math.min(x1, x2), y: Math.min(y1, y2), w: Math.abs(x1 - x2), h: Math.abs(y1 - y2) });
  plotno.addEventListener("pointerdown", (e) => {
    if ($("okno-podglad").checked || e.button || e.target.closest("button")) return;
    plotno.setPointerCapture(e.pointerId);
    start = { p: punkt(e), z: wOknie(), ramka: ramka({ x: 0, y: 0, w: 0, h: 0 }) };
    $("pola").append(start.ramka);
  });
  plotno.addEventListener("pointermove", (e) => {
    if (!start) return;
    const nowa = ramka(pole(start.p, punkt(e)));
    start.ramka.replaceWith(nowa);
    start.ramka = nowa;
  });
  plotno.addEventListener("pointerup", (e) => {
    if (!start) return;
    const { p, z } = start;
    start.ramka.remove();
    start = null;
    const nowe = pole(p, punkt(e));
    const r = plotno.getBoundingClientRect();
    // Samo kliknięcie to nie zaznaczenie.
    if ((nowe.w * r.width) / 10000 >= 5 && (nowe.h * r.height) / 10000 >= 5) zmienZamazanie(z, { dodaj: [nowe] });
  });
  plotno.addEventListener("pointercancel", () => {
    start?.ramka.remove();
    start = null;
  });
}

async function sprawdzZamazywanie() {
  try {
    const { zostalo, blad } = await (await fetch("api/zamazywanie")).json();
    const czekalo = D.zdjecia.some((z) => z.czeka);
    $("zamazywanie-stan").textContent = blad
      ? `Nie wszystko się udało: ${blad}`
      : zostalo
        ? `Szukam twarzy i tablic, zostało zdjęć: ${zostalo}. Do tego czasu klient ich nie zobaczy.`
        : D.zamazuj
          ? "Program może coś przeoczyć, dlatego przejrzyj zdjęcia przed wysłaniem strony."
          : "Pojedyncze zdjęcie zamażesz przyciskiem przy nim.";
    $("zamazane-gotowe").hidden = !(czekalo && zostalo < D.zdjecia.filter((z) => z.czeka).length);
    if (zostalo || czekalo) setTimeout(sprawdzZamazywanie, 3000);
  } catch {
    setTimeout(sprawdzZamazywanie, 5000);
  }
}

async function przelaczZamazywanie() {
  const wszystkie = $("zamazuj").checked;
  if (!wszystkie && !confirm("Wyłączyć zamazywanie na wszystkich zdjęciach? Po wysłaniu strony klient zobaczy twarze i tablice.")) {
    $("zamazuj").checked = true;
    return;
  }
  try {
    await kolejkaOpisow;
    await zapisaneZamazania();
    await wyslijJson("api/zamazuj", { wszystkie });
    przeladuj();
  } catch (e) {
    $("zamazuj").checked = !wszystkie;
    komunikat(`Nie udało się zmienić zamazywania: ${e.message}`);
  }
}

function uruchomZamazywanie() {
  $("zamazywanie").hidden = false;
  $("zamaz").hidden = false;
  $("zamazuj").checked = D.zamazuj;
  $("zamazuj").addEventListener("change", przelaczZamazywanie);
  $("zamazane-gotowe").addEventListener("click", przeladuj);
  const poFolderach = [...D.zdjecia].sort((a, b) => porownaj(nazwaFolderu(a), nazwaFolderu(b)) || porownajNazwy(a, b));
  $("przejrzyj").addEventListener("click", () => otworzOkno(poFolderach, 0));
  $("zamaz").addEventListener("click", () => otworzOkno(otwarte.zdjecia, otwarte.i));
  $("okno-poprz").addEventListener("click", () => przesunOkno(-1));
  $("okno-nast").addEventListener("click", () => przesunOkno(1));
  $("okno-zamknij").addEventListener("click", () => $("okno").close());
  $("okno-szukaj").addEventListener("click", szukaj);
  $("okno-tryb").addEventListener("change", (e) => zmienZamazanie(wOknie(), { tryb: e.target.value }));
  $("okno-podglad").addEventListener("change", () => zapisaneZamazania().then(() => okno && rysujOkno()));
  $("okno-foto").addEventListener("load", dopasujPlotno);
  addEventListener("resize", dopasujPlotno);
  $("okno").addEventListener("close", () => {
    zapisaneZamazania().then(() => {
      if ($("okno").open) return; // otwarte ponownie, zanim skończył się zapis
      if (okno && bladZamazania) dopisz(bladZamazania);
      okno = null;
      if (otwarte) pokazFoto(otwarte.zdjecia[otwarte.i]);
      rysujPanel();
    });
  });
  addEventListener("beforeunload", (e) => {
    if (czekaZamazan) e.preventDefault(); // zamknięcie karty przerwałoby zapis
  });
  uruchomRysowanie();
  sprawdzZamazywanie();
}

// ---- Start -------------------------------------------------------------------------------------

window.startMapy = () => {
  mapa = new google.maps.Map($("mapa"), {
    center: { lat: 52.1, lng: 19.4 },
    zoom: 6,
    streetViewControl: true,
    clickableIcons: false,
  });
  klaster = new markerClusterer.MarkerClusterer({ map: mapa, markers: [] });
  mapa.addListener("click", (e) => {
    if (!wybrane.size) return;
    const z = D.zdjecia.filter((x) => wybrane.has(x.id));
    zapisz(z, { lat: e.latLng.lat(), lng: e.latLng.lng() });
  });
  rysujPinezki();
  dopasujWidok();
};
window.gm_authFailure = () => dopisz("Google odrzucił klucz mapy. Sprawdź klucz i dozwolone adresy strony.");

D.zdjecia.sort(porownajNazwy);
document.title = D.edycja ? "Konfigurator Mapy" : D.tytul;
if (D.edycja) {
  $("wersja").hidden = false;
  $("wersja").textContent = `Geo-mapa ${D.wersja}`;
}
$("tytul").textContent = D.tytul;
$("edycja").addEventListener("input", zachowajSzkice); // zwykłe odświeżenie w trakcie pisania
$("edycja").addEventListener("change", zapiszOpis);
$("edycja").addEventListener("submit", (e) => {
  e.preventDefault();
  zapiszOpis();
});
$("zamknij").addEventListener("click", zamknij);
$("poprz").addEventListener("click", () => przesun(-1));
$("nast").addEventListener("click", () => przesun(1));
$("cofnij").addEventListener("click", () => zapisz([otwarte.zdjecia[otwarte.i]], null));
addEventListener("keydown", (e) => {
  if (e.target.closest?.("input, textarea, select")) return; // strzałki w polu przesuwają kursor
  if ($("okno").open) {
    if (e.key === "ArrowLeft") przesunOkno(-1);
    if (e.key === "ArrowRight") przesunOkno(1);
    return; // Escape zamyka okno samo
  }
  if (e.key === "Escape") zamknij();
  if (e.key === "ArrowLeft") przesun(-1);
  if (e.key === "ArrowRight") przesun(1);
});
uruchomUchwyt();
if (pamiec() > 0) wysokosc = pamiec();
rysujPanel();
if (wysokosc !== null) ograniczWysokosc(wysokosc);
if (D.edycja) {
  przywrocSzkice();
  rysujPowtorkiIUsuniete();
  try {
    const ostrzezenie = sessionStorage.getItem("ostrzezenie"); // sprzed odświeżenia po usunięciu zdjęć
    sessionStorage.removeItem("ostrzezenie");
    if (ostrzezenie) dopisz(ostrzezenie);
  } catch {}
  $("usun").addEventListener("click", () => usun([otwarte.zdjecia[otwarte.i].id], true));
  uruchomZamazywanie();
  $("usun-wybrane").addEventListener("click", () => usun([...wybrane], true));
  $("nowe-zmiany").addEventListener("click", przeladuj);
}
if (D.zmiany !== undefined) {
  $("wysylka").hidden = false;
  $("wyslij").addEventListener("click", wyslijStrone);
  sprawdzSynchro();
  setInterval(sprawdzSynchro, 4000);
}

const parametry = new URLSearchParams({ callback: "startMapy", language: "pl", region: "PL", loading: "async" });
if (D.klucz) parametry.set("key", D.klucz);
const skrypt = el("script", { src: `https://maps.googleapis.com/maps/api/js?${parametry}`, async: true });
skrypt.addEventListener("error", () => dopisz("Nie udało się wczytać Map Google. Sprawdź połączenie z internetem."));
document.head.append(skrypt);
