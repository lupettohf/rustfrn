'use strict';
const LANGS = { en: 'English', it: 'Italiano', de: 'Deutsch', fr: 'Français' };
const TEXTS = {
  en: {
    intro: 'Makes the KV4P HT an FRN gateway that needs no computer. One firmware for all boards from v1.x to v2.1, VHF and UHF.',
    status: 'Experimental: sending and receiving by radio have not been tested on a real board yet. Use a dummy load at first.',
    cable: 'Connect the board by USB.',
    press: 'Press the button and choose the board’s port. It is usually called CP2102 or CH340.',
    erase: 'Asked whether to erase the device, leave the box empty: the factory’s description of the board would be lost.',
    setup: 'Then join the Wi-Fi network “FRN-Setup-…” and open http://192.168.71.1.',
    install: 'Install',
    browser: 'This browser cannot reach USB devices. Use Chrome, Edge or Firefox on a computer.',
    https: 'Installing works only over HTTPS.',
    original: 'The original firmware can be installed again at',
    language: 'Language',
  },
  it: {
    intro: 'Trasforma il KV4P HT in un gateway FRN che non ha bisogno di un computer. Un solo firmware per tutte le schede dalla v1.x alla v2.1, VHF e UHF.',
    status: 'Sperimentale: trasmissione e ricezione via radio non sono ancora state provate su una scheda reale. All’inizio usare un carico fittizio.',
    cable: 'Collegare la scheda via USB.',
    press: 'Premere il pulsante e scegliere la porta della scheda. Di solito si chiama CP2102 o CH340.',
    erase: 'Alla domanda se cancellare il dispositivo (“Erase device”), lasciare vuota la casella: si perderebbe la descrizione della scheda scritta in fabbrica.',
    setup: 'Poi collegarsi alla rete Wi-Fi “FRN-Setup-…” e aprire http://192.168.71.1.',
    install: 'Installa',
    browser: 'Questo browser non può accedere ai dispositivi USB. Usare Chrome, Edge o Firefox su un computer.',
    https: 'L’installazione funziona solo con HTTPS.',
    original: 'Il firmware originale si può reinstallare da',
    language: 'Lingua',
  },
  de: {
    intro: 'Macht das KV4P HT zu einem FRN-Gateway, das keinen Computer braucht. Eine Firmware für alle Platinen von v1.x bis v2.1, VHF und UHF.',
    status: 'Experimentell: Senden und Empfangen über Funk sind noch nicht auf einer echten Platine getestet. Zuerst eine Dummy-Load verwenden.',
    cable: 'Die Platine über USB anschließen.',
    press: 'Den Knopf drücken und den Anschluss der Platine wählen. Er heißt meist CP2102 oder CH340.',
    erase: 'Bei der Frage, ob das Gerät gelöscht werden soll („Erase device“), das Kästchen leer lassen: Die Beschreibung der Platine ab Werk ginge verloren.',
    setup: 'Danach mit dem WLAN „FRN-Setup-…“ verbinden und http://192.168.71.1 öffnen.',
    install: 'Installieren',
    browser: 'Dieser Browser hat keinen Zugriff auf USB-Geräte. Chrome, Edge oder Firefox auf einem Computer verwenden.',
    https: 'Die Installation geht nur über HTTPS.',
    original: 'Die ursprüngliche Firmware gibt es bei',
    language: 'Sprache',
  },
  fr: {
    intro: 'Fait du KV4P HT une passerelle FRN qui se passe d’ordinateur. Un seul firmware pour toutes les cartes de v1.x à v2.1, VHF et UHF.',
    status: 'Expérimental : l’émission et la réception radio n’ont pas encore été essayées sur une vraie carte. Utiliser d’abord une charge fictive.',
    cable: 'Brancher la carte en USB.',
    press: 'Appuyer sur le bouton et choisir le port de la carte. Il s’appelle en général CP2102 ou CH340.',
    erase: 'À la question d’effacer l’appareil (« Erase device »), laisser la case vide : la description de la carte écrite en usine serait perdue.',
    setup: 'Rejoindre ensuite le réseau Wi-Fi « FRN-Setup-… » et ouvrir http://192.168.71.1.',
    install: 'Installer',
    browser: 'Ce navigateur n’a pas accès aux appareils USB. Utiliser Chrome, Edge ou Firefox sur un ordinateur.',
    https: 'L’installation ne fonctionne qu’en HTTPS.',
    original: 'Le firmware d’origine peut être réinstallé depuis',
    language: 'Langue',
  },
};
const select = document.querySelector('#lang');

function show(lang) {
  document.documentElement.lang = lang;
  for (const e of document.querySelectorAll('[data-t]')) e.textContent = TEXTS[lang][e.dataset.t];
  select.ariaLabel = TEXTS[lang].language;
  select.value = lang;
}

for (const [k, name] of Object.entries(LANGS)) select.add(new Option(name, k));
select.onchange = () => show(select.value);
const wanted = new URLSearchParams(location.search).get('lang');
show([wanted, ...navigator.languages.map((l) => l.slice(0, 2))].find((l) => Object.hasOwn(LANGS, l)) || 'en');
fetch('firmware/manifest.json')
  .then((r) => r.json())
  .then((m) => { document.querySelector('#version').textContent = m.version; })
  .catch(() => {});
