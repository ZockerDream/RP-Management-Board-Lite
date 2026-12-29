# Funktionsauswahl für RP-Management-Board Lite

Setze ein `x` in die Klammer, wenn die Funktion in die Lite-Version soll: `[ ]` → `[x]`.
Wenn du nur einen Teil davon willst, schreib es einfach hinter die Zeile.

`→` heißt: braucht diese andere Funktion.

## 1. Basis (Konto und Zugang)

- [x] **Login und Logout**: Anmeldung mit E-Mail und Passwort, Sitzungen
- [x] **Benutzerverwaltung**: anlegen, bearbeiten, sperren, Zugangsablauf
- [x] **Einladungen und Registrierung**: per Link bzw. Selbstregistrierung
- [x] **Passwort zurücksetzen per E-Mail** → SMTP
- [x] **2FA**: Authenticator-App mit Wiederherstellungscodes
- [x] **Rollen und Rechte**: eigene Rollen, Rechte-Matrix
- [x] **Appweite Gruppen**: Mitglieder und Rollen, Zuordnung per E-Mail-Domain
- [x] **Profil-Einstellungen**: Name, Sprache, Währung, Zeitzone, Wochenstart
- [x] **Benachrichtigungen**: Glocke in der App
- [x] **Benachrichtigungen per E-Mail** → Benachrichtigungen, SMTP

## 2. Organisation

- [x] **Organisationen**: Mitglieder und gemeinsame Daten
- [x] **Ränge** mit Rechten je Funktion → Organisationen
- [x] **Gruppen und Einzelrechte** in der Organisation → Organisationen

## 3. Finanzen

- [x] **Konten**: persönlich und geteilt, mit Kontostand und Kategorien
- [x] **Transaktionen**: Buchungen mit Suche, Filter, Beleg, CSV-Export → Konten
- [ ] **Buchungen per Screenshot** (Texterkennung) → Transaktionen
- [ ] **Umbuchungen**: zwischen Konten und an andere Benutzer → Konten
- [x] **Zinsen** auf Konten → Konten
- [ ] **Budgets**: Ausgabenlimits je Zeitraum → Transaktionen
- [x] **Daueraufträge** → Transaktionen
- [ ] **Sparziele** → Konten
- [ ] **Berichte**: Auswertungen, Export, geplante Berichte → Transaktionen
- [ ] **Rechnungen und Angebote** mit PDF → Organisationen, Konten
- [ ] **Kasse** mit Tagesabschluss → Organisationen, Konten

## 4. Arbeitszeit und Gehalt

- [x] **Stundenzettel**: Ein- und Ausstempeln, Projektzeiten, Monatsübersicht, PDF
- [ ] **Gehaltslauf**: Festgehalt pro Tag und Überstundenbonus → Stundenzettel, Konten
- [ ] **Lohnzettel als PDF** → Gehaltslauf

## 5. Dienst

- [ ] **Pinnwand**: Ankündigungen mit „gelesen von“ → Organisationen
- [ ] **Umfragen** → Organisationen
- [ ] **Dienstplan**: Schichten, Tausch, „Im Dienst“ → Organisationen
- [ ] **Abwesenheiten**: Urlaub, krank, inaktiv → Organisationen
- [ ] **Bewerbungen** → Organisationen
- [ ] **Personalakte**: Einstellung, Beförderung, Verwarnung → Organisationen
- [ ] **Lager**: Ausrüstung ausgeben und zurücknehmen → Organisationen
- [ ] **Einsätze und Funk**: Einheiten, Status 1–6, Funkbuch → Organisationen
- [ ] **Discord-Meldungen** per Webhook → Organisationen

## 6. Akten (Polizei, Medics und Co.)

- [x] **Personenliste**: alle Personen, CSV-Import und -Export
- [x] **Personenakten**: Stammdaten, Foto, Vermerke, Einträge → Personenliste
- [ ] **Fallakten**: Aktenzeichen, Beteiligte, Einträge, Anhänge → Personenliste
- [ ] **Aktenarten und beschränkte Akten** → Fallakten
- [ ] **Berichte mit Freigabe** und Vorlagen → Fallakten
- [ ] **Beweismittel** mit Übergabekette → Fallakten
- [ ] **Fahndungen** → Fallakten
- [ ] **Fahndungsboard** (Vollbild) → Fahndungen
- [ ] **Strafkatalog und Anklagepunkte** → Fallakten
- [ ] **Bußgeldrechner** → Strafkatalog
- [ ] **Akten als PDF** → Fallakten

## 7. Nachweise und Wissen

- [x] **Lizenzen**: Arten, Gültigkeit, Sperre, Entzug → Personenliste
- [ ] **Schulungen**: Termine, Teilnahme, Nachweise
- [ ] **Tests zu Schulungen** direkt im Tool → Schulungen
- [ ] **Dokumentationen**: Gesetze, Anleitungen in Kategorien

## 8. Fahrzeuge und Objekte

- [x] **Fahrzeuge** (privat oder Organisation) mit Bildern
- [x] **Häuser** mit verschlüsseltem Tür-PIN
- [x] **Schlüssel**: Ausgabe, Rückgabe, QR-Code → Fahrzeuge oder Häuser
- [x] **Verwaltung**: Übersicht, Kosten, Protokoll → Fahrzeuge, Häuser oder Schlüssel
- [ ] **Kosten automatisch buchen** (Preis am Objekt) → Daueraufträge
- [x] **Fuhrpark** der Organisation mit Kontrollrunden → Organisationen
- [ ] **Blitzer**: Standorte mit Bild

## 9. Zusammenarbeit

- [x] **Kalender**: Monat, Woche, Tag, Agenda
- [x] **Automatische Termine** aus anderen Funktionen → Kalender
- [ ] **iCal-Abo** → Kalender
- [ ] **Google-/Microsoft-Kalender und Kontakte importieren** → Kalender
- [x] **Notizblock** mit Tags und Archiv
- [x] **ToDos** mit Deadline

## 10. Sport und Musik

- [x] **Laufen** (Strecken und Bestenliste) → Organisationen
- [ ] **Schwimmen** → Organisationen
- [ ] **Biken** → Organisationen
- [ ] **Musik vom Server** (mit Upload)
- [ ] **Spotify**

## 11. Oberfläche

- [x] **Dashboard**: Kennzahlen und Diagramme → Transaktionen
- [x] **Dashboard selbst anpassen** (Module verschieben) → Dashboard
- [x] **Globale Suche** (Strg+K)
- [x] **Hell-/Dunkelmodus und Akzentfarben**
- [x] **Handy-Ansicht**

Design (im großen Board wählt jeder selbst, für Lite reicht vielleicht eins):

- [ ] V1 Klassisch: flach, Seitenleiste
- [ ] V2 Glass: Glas-Optik, Seitenleiste, eigenes Hintergrundbild
- [ ] V3 Modern: flach, Navigation oben
- [x] V4 Modern Glass: Glas-Optik, Navigation oben

## 12. Administration und Betrieb

- [x] **Server-Einstellungen**: App-Name, Passwortregeln, Wartungsmodus
- [x] **Funktionen an- und abschalten**
- [x] **Audit-Log**
- [x] **Backups**: geplant und von Hand
- [ ] **API-Schlüssel und Webhooks**
- [x] **Fehler melden und Tickets**
- [x] **Hilfe-Seite**
- [x] **Changelog-Seite**
- [x] **Impressum und Datenschutz**

## Eigene Wünsche

-
