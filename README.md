# CdR Toolkit — native Rust-versie

Dit project is de native Rust-versie van de CdR Toolkit. De broncode staat
volledig in deze projectmap.

## Nieuw in 2.5.3

- Logregels sluiten direct op elkaar aan. Lange meldingen lopen automatisch door en blijven selecteerbaar.
- De uitklapmenu's en zijbalk zijn compacter. Het logboek tekent alleen de zichtbare berichten.
- Kies **Bestand → Configuratiemap openen** om in Verkenner naar de map met `config.json` te gaan. Ook bij een verplaatste map Documenten opent de app de gebruikte locatie.
- Camera's verwerken voorbeeldbeelden op de achtergrond. De scriptbibliotheek wordt alleen bij openen of vernieuwen ingelezen. Taakplanner blokkeert het menu niet tijdens het maken of verwijderen van een planning.

## Nieuw in 2.5.2

De webinterface heeft één werkbalk bovenaan. Op een aanraakscherm opent **Invoer** de muis- en toetsenbordknoppen. Op kleine schermen staan de verbindingsstatistieken onder **Instellingen**.

### Gebruikers en actieve sessies

Het bestaande account blijft beheerder. Stop de webserver in de Windows-app en kies **Remote desktop → Gebruikersrechten → Gebruiker toevoegen**. Kies een rol, stel een eigen wachtwoord in en koppel een authenticator. Start de server daarna opnieuw. Je kunt op dezelfde plek rollen wijzigen en extra accounts verwijderen.

| Rol | Toegang in de webinterface |
|---|---|
| Gast | Scherm bekijken en lokaal zoomen met Ctrl + muiswiel |
| Ondersteuning | Ook muis, toetsenbord, monitorselectie, kwaliteit en resolutie |
| Beheerder | Ook bestanden, klembord, pc-audio, sessiebeheer en computeradresboek |

De rollen beperken de functies van de webserver. Ondersteuning kan via muis en toetsenbord de aangemelde Windows-sessie bedienen. Geef deze rol alleen aan iemand die je met die Windows-rechten vertrouwt.

In de Windows-app of via **Beheer → Actieve sessies** zie je gebruiker, rol, IP-adres en aanmeldtijd. Na 15 seconden zonder verzoek wordt een sessie als inactief gemarkeerd. Kies **Verbreken** om de toegang van dat apparaat in te trekken. Een sessie verloopt na acht uur.

### Computeradresboek en Wake-on-LAN

Voeg in de Windows-app of via **Beheer → Computeradresboek** een naam en hostnaam of IPv4-adres toe. Vul ook het MAC-adres van de doelcomputer in voor **Wekken**. Het adresboek staat op de host. **Verbinden** opent de andere computer op poort 8765. Daar moet de remote-webserver draaien en meld je je apart aan.

De host verzendt het Wake-on-LAN-pakket lokaal via UDP-poort 9. De host moet aanstaan en de doelcomputer moet Wake-on-LAN ondersteunen en hebben ingeschakeld. Verzending bevestigt alleen dat het pakket is verstuurd.

## Remote Desktop met WebRTC

Open de bestaande LAN-link of scan de QR-code. De browser probeert automatisch een directe WebRTC-verbinding met H.264. De host gebruikt de ingebouwde FFmpeg en probeert achtereenvolgens NVIDIA NVENC, Intel Quick Sync, AMD AMF en software-encoding met libx264. Alleen de video-encoding wordt versneld. Schermopname en compositie blijven op de host. Zonder actieve kijker stopt de videoproductie.

De statusbalk toont de gebruikte encoder, resolutie, fps, rondlooptijd, videobitrate, videovolume, verloren pakketten en sessieduur. Bij geblokkeerde UDP of ontbrekende codec schakelt de pagina terug naar MJPEG of losse JPEG-beelden. Dan zijn fps en datavolume gebaseerd op de host en wordt de reactietijd via HTTP gemeten. Kies **Instellingen → Opnieuw verbinden** om WebRTC opnieuw te proberen. Er is geen externe STUN- of TURN-dienst ingesteld.

**Gebruik een vertrouwd LAN of VPN.** De WebRTC-mediaverbinding is versleuteld. Aanmelden, signalering, bediening, bestandsoverdrachten, pc-audio en JPEG gebruiken nog HTTP. Maak geen port-forward.

### Bediening

- Klap de werkbalk in met het pijltje en open hem weer met **Menu**. Stel automatisch verbergen, statistieken, beeldkwaliteit en thema in via **Instellingen**.
- Tik om te klikken, druk lang voor rechtsklik en tik tweemaal met vasthouden om te slepen. **Direct** schakelt naar relatieve touchpadbediening. Een pen werkt als muis via Pointer Events.
- Scroll met twee vingers bij 1×. Knijp om te zoomen en beweeg met twee vingers om het vergrote beeld te verschuiven. Met een muis werkt Ctrl + muiswiel. Kies **1×** om terug te gaan.
- Tik met drie vingers voor het toetsenbord of veeg horizontaal voor een ander scherm. Sommige mobiele systemen reserveren deze gebaren. De knoppen blijven dan beschikbaar. **F1–12** opent de functietoetsen.
- Voeg de pagina via de browser toe aan het beginscherm. Installatie, rechtstreeks schrijven in lokale mappen en toegang tot het systeemklembord hangen af van de browser en kunnen HTTPS vereisen. De app heeft een actieve verbinding nodig.

### Bestanden

Kies een externe doelmap en selecteer lokale bestanden of een map. Sleep bestanden tussen de panelen of rechtstreeks naar het scherm om ze na bevestiging op het Windows-bureaublad te plaatsen. Gebruik **★** om een externe map te bewaren. Favorieten, recente paden en voorkeuren worden in deze browser opgeslagen.

Overdrachten lopen achter elkaar in blokken van 1 MiB met CRC32-foutcontrole. Compressie wordt gebruikt als dat ruimte bespaart en de browser dit ondersteunt. Pauzeer en hervat in hetzelfde tabblad. Na een uur inactiviteit vervalt de overdracht. Sluiten of herladen van het tabblad wist de wachtrij. De host vervangt een bestaand bestand pas nadat de upload compleet is.

Download een externe map als ZIP. De host maakt hiervoor eerst een tijdelijk archief en slaat Windows-koppelingen en andere reparse points over. Zonder lokale maptoegang verzamelt de browser de download in het geheugen en bepaalt hij hoe dubbele namen worden verwerkt. Bij mapselectie via een bestandsveld kunnen lege mappen ontbreken.

**Bekijk** opent ondersteunde afbeeldingen, tekstbestanden en PDF's tot 20 MB. Tekstvoorbeelden zijn beperkt tot 250.000 tekens. Voor JPEG en PNG tot 16 MB zijn er miniaturen. Plak afbeeldingen via Ctrl+V of gebruik de klembordknoppen. Zonder schrijfrechten op het klembord wordt de ontvangen afbeelding als PNG gedownload.

## Nieuw in 2.5.1

- Professionele native interface met consistente kaarten, spacing,
  typography en verbeterde knoppen
- Ingebouwde FFmpeg 9.1: camera's en opnames werken zonder aparte installatie
- Donker navigatiepaneel, beter contrast en vernieuwde thema's
- Betere camera solo-weergave, rasterweergave en statusfeedback
- Remote desktop schakelt bij het inloggen naar Full HD (of de dichtstbijzijnde
  ondersteunde resolutie); bij het stoppen wordt de oorspronkelijke resolutie
  hersteld

## Functionaliteiten

- Volledig onderhoud: Winget, Windows Update, drivers/firmware en cleanup
- Winget installeren, zoeken en top-25-apps
- Netwerkinfo, DNS-flush, diagnose en netwerkreset
- Remote desktop via een account-beveiligde webinterface
  - scherm delen en bedienen
  - meerdere beeldschermen; geselecteerde schermknoppen worden groen
  - Safari/iPad-aanraakbediening met muis-, scroll-, rechtsklik- en toetsenbordmodus
  - WebRTC met H.264, MJPEG en JPEG als terugval
  - beeldkwaliteit instelbaar en live FPS-/resolutiestatus met automatisch opnieuw verbinden
  - optionele pc-audio via WASAPI-loopback, gestart na een expliciete klik in de browser
  - QR-codes voor authenticatorinstelling en het openen van de LAN-link op een apparaat
  - tekst kopiëren en plakken tussen apparaat en pc met Ctrl+C / Ctrl+V
  - sneltoetsen met Ctrl, Alt, Shift en Windows; menu "Stuur toetsen…" voor
    combinaties die je eigen apparaat zelf afvangt, zoals Ctrl+Shift+Esc
  - bestanden via twee mapvensters met drag-and-drop kopiëren tussen host en apparaat
  - lokale mapnavigatie; ontvangen bestanden worden rechtstreeks opgeslagen als de browser dat toestaat, anders gedownload
  - aanmelden met gebruikersnaam, Argon2id-wachtwoordhash en TOTP-authenticatorcode
  - automatische UPnP-poortopening is uitgeschakeld; gebruik voor externe toegang een VPN
- RTSP-, ONVIF- en Google Nest-camera's
- Cameraraster, opnames, bestandsbeheer en webviewer voor een Nest Hub
- Ziggo TV in een apart WebView2-venster met behouden cookies en positie
- Office ICS-agenda met maandweergave en eenvoudige DAILY/WEEKLY-herhalingen
- Scripts-bibliotheek van charlesderidder.nl
- Thema's: standaard, donker en hoog contrast
- Persistente instellingen via Windows DPAPI
- Logging, export, herstelacties, Taakplanner en zelf-update
- `--auto` voor onbeheerd dagelijks/wekelijks onderhoud

### Remote-beveiliging

Stel via **Remote desktop → Account / authenticator instellen** een eigen
gebruikersnaam, wachtwoord en TOTP-authenticator in. Er is geen standaard
remote-wachtwoord. Het wachtwoord wordt met Argon2id gehasht; de
authenticator-sleutel wordt lokaal met Windows DPAPI versleuteld. Inloggen
wordt tijdelijk afgeremd na herhaalde mislukte pogingen en browsersessies
verlopen na acht uur.

De webserver gebruikt momenteel HTTP, dus het netwerkverkeer zelf is niet
versleuteld. Gebruik alleen een vertrouwd LAN of VPN (bijvoorbeeld Tailscale
of WireGuard). Stel geen routerport-forward in. De QR-koppeling bevat alleen
het LAN-adres; aanmelden blijft verplicht.

De app gebruikt dezelfde datamap en configuratiesleutels als de Python-versie:

```text
Documenten\CharlesOnderhoud\
  config.json
  logs\
  scripts\
  opnames\
  bin\ffmpeg-bundled\
  webview2\
```

Bestaande camera-URL's en Nest-tokens die met de Python-versie zijn
opgeslagen blijven leesbaar. Het oude remote-wachtwoord wordt niet meer
gebruikt; stel lokaal een nieuw remote-account met authenticator in.

## Eisen

- Windows 10 of 11
- Rust stable (`rustup` met MSVC-target)
- Microsoft Visual C++ Build Tools
- WebView2-runtime voor Ziggo TV
- Winget voor app-updates
- Geen aparte FFmpeg-installatie: FFmpeg is ingebouwd in `CdR-Toolkit.exe`

## Zelf bouwen

Dubbelklik op `build_exe.bat`, of voer uit vanuit deze map:

```bat
build_exe.bat
```

Voor een release zonder lokale profiel- en projectpaden gebruikt het batchbestand
`build_release.ps1`. Dit vervangt de paden tijdens compilatie en controleert de
executable voordat deze naar `dist` gaat. Ook `publiceer.bat` controleert de
executable. Een gewone Cargo-build voert deze stappen niet uit.

Alleen de gecontroleerde executable in de buildmap maken kan ook rechtstreeks:

```bat
powershell.exe -NoProfile -ExecutionPolicy Bypass -File .\build_release.ps1
```

De gebruiksklare bestanden komen in:

```text
dist\CdR-Toolkit.exe
dist\README.md
```

FFmpeg wordt bij de eerste camera- of WebRTC-start vanuit de ingebouwde payload
uitgepakt naar `Documenten\CharlesOnderhoud\bin\ffmpeg-bundled`. De executable
start zichzelf éénmalig verhoogd via UAC als dat nodig is. Er is geen
Python-runtime, PyInstaller of aparte FFmpeg-installatie nodig.

## Broncode aanpassen

```text
src\
  app.rs          native UI, pagina's, menu's en taakstatussen
  admin.rs        UAC, admin- en reboot-detectie
  agenda.rs       ICS-parser en agenda-herhalingen
  camera.rs       RTSP/ONVIF/Nest-streams, webviewer en opnames
  config.rs       JSON-config en migratie uit de oude locatie
  crypto.rs       Windows DPAPI-versleuteling
  ffmpeg.rs       Ingebouwde FFmpeg uitpakken en controleren
  logger.rs       logging naar UI en bestand
  maintenance.rs  Winget, Windows Update, drivers, cleanup en herstel
  nest.rs         Google OAuth en Smart Device Management API
  network.rs      netwerkdiagnose en herstel
  onvif.rs        ONVIF SOAP-detectie
  process.rs      verborgen subprocessen met live output
  remote.rs       remote-webserver, schermopname, invoer en audio
  remote/         WebRTC, bestandsoverdrachten en ingebouwde webinterface
  remote_auth.rs  wachtwoordhashing, TOTP en QR-codes
  scripts.rs      scripts-bibliotheek
  updater.rs      updatecontrole, download, checksum en vervanging
  upnp.rs         bestaande netwerkhulpfuncties; remote opent geen UPnP-poorten
  ziggo.rs        WebView2-viewer
```

Gebruik na wijzigingen:

```bat
cargo fmt
cargo test
cargo clippy --all-targets
build_exe.bat
```

## Testen vanuit broncode

```bat
cargo run
cargo run -- --auto
cargo run -- --ziggo-viewer
```

Omdat de app administratorrechten vereist kan Windows een UAC-prompt tonen.

