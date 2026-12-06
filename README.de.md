# TinyPlayer

[English](README.en.md) | [简体中文](README.md) | [繁體中文](README.zh-TW.md) | [日本語](README.ja.md) | [한국어](README.ko.md) | [Español](README.es.md) | Deutsch | [Français](README.fr.md)

Ein lokaler Videoplayer mit persönlicher Mediathek für Windows und macOS, gebaut mit Rust, egui (OpenGL) und libmpv. Ziel: schnell, stabil und sparsam.

Die Oberfläche gibt es derzeit nur auf vereinfachtem Chinesisch und Englisch.

## Funktionen

- **Wiedergabe**: libmpv mit Hardware-Dekodierung, Geschwindigkeit, Einzelbild-Schritte, A-B-Schleife, Kapitel und Lesezeichen, Vorschau auf der Fortschrittsleiste, Weiterschauen, Sleep-Timer
- **Bild und Ton**: Seitenverhältnis, schwarze Ränder zuschneiden, Drehen und Spiegeln, Farbe, Bildverbesserung, HDR-Tonemapping, Zwischenbildberechnung; Tonspur, Kanäle, Verzögerung, 10-Band-Equalizer, Lautstärkenormalisierung, Lautstärke pro Ausgabegerät
- **Untertitel**: automatisch laden, doppelte Untertitel, Größe, Position, Schrift, Farbe und Kontur, Verzögerung
- **Fenster**: Vollbild, randlose Wiedergabe, Bild-in-Bild, immer im Vordergrund, merkt sich die Fensteranordnung, mehrere Fenster
- **Mehrfachansicht**: bis zu 4 Videos gleichzeitig in einem Fenster, frei aufteilbar; gekoppelt oder nur mit dem Ton des ausgewählten Videos
- **VR-Panorama**: 180°- / 360°-Videos auf einem normalen Bildschirm ansehen
- **Mediathek**: Ordner-Scan und Vorschaubilder, Tags, Favoriten, Sammlungen, meistgespielt, Suche, Umbenennen, Verschieben zwischen Laufwerken, Suche nach möglichen Duplikaten, Passwort für die Mediathek, Papierkorb (Löschen rückgängig machbar, Wiederherstellen oder Leeren mit einem Klick)
- **Statistik**: wie lange du täglich schaust und zu welcher Tageszeit; gespeichert werden nur Dauer und Uhrzeit, nie was du gesehen hast
- **Sonstiges**: nur eine Instanz, Dateizuordnungen (Windows-Installer), Medientasten des Systems, kein Ruhezustand während der Wiedergabe, Updates in der App, privater Modus, dunkles/helles Design

## Download

Unter [Releases](https://github.com/calabli/TinyPlayer/releases) herunterladen:

- Windows x64: `-setup.exe` (Installer, keine Administratorrechte nötig) oder `.zip` (portabel)
- macOS (Apple Silicon): `.dmg`; öffnen und TinyPlayer in „Programme“ ziehen

Die Pakete sind nicht mit einem kostenpflichtigen Zertifikat signiert, daher können Windows SmartScreen oder macOS sie beim ersten Öffnen blockieren. Unter macOS einmal öffnen und dann in Systemeinstellungen → Datenschutz & Sicherheit auf „Dennoch öffnen“ klicken.

## Dokumentation

Die ausführliche Dokumentation gibt es nur auf vereinfachtem Chinesisch:

| Dokument | Inhalt |
|---|---|
| [Produktdokumentation](docs/product.md) | Überblick, alle Funktionen und ihre Regeln, Tastenkürzel, Einstellungen, Leistung, Datenschutz, bekannte Einschränkungen, Pläne |
| [Technische Dokumentation](docs/architecture.md) | Architektur, Modulübersicht, Rendering-Pipeline, Mehrfachansicht, Datenspeicherung, Systemintegration, Updates, Build und Release, Fehlersuche, Entwicklungskonventionen |
| [Änderungsprotokoll](CHANGELOG.en.md) | Änderungen jeder Version (auf Englisch) |
| [Lizenzen von Drittanbietern](THIRD_PARTY.en.md) | Lizenzen von libmpv und anderen Komponenten (vor dem Weitergeben lesen; auf Englisch) |

## Bauen und starten

```bash
cargo run --release -- "D:/path/to/video.mp4"
```

Das Build-Skript kopiert libmpv aus `third_party/mpv/<platform>/` neben die ausführbare Datei:

| Plattform | Benötigte Datei |
|---|---|
| Windows | `third_party/mpv/windows/libmpv-2.dll` (aus dem Paket `mpv-dev-x86_64` von [shinchiro/mpv-winbuild-cmake](https://github.com/shinchiro/mpv-winbuild-cmake/releases)) |
| macOS | `third_party/mpv/macos/libmpv.2.dylib` (nach `brew install mpv` aus Homebrew kopieren und seine Bibliotheken mitliefern) |

libmpv ist groß und liegt daher nicht in git.

## Pakete erstellen

| Plattform | Befehl | Ergebnis |
|---|---|---|
| Windows | `powershell -ExecutionPolicy Bypass -File scripts\package-windows.ps1` | `dist\TinyPlayer-<version>-windows-x64.zip` (portabel: entpacken und starten, etwa 48 MB). Ist [Inno Setup](https://jrsoftware.org/isinfo.php) installiert, zusätzlich ein `-setup.exe`-Installer, der keine Administratorrechte braucht |
| macOS | `scripts/package-macos.sh` (braucht `brew install mpv dylibbundler` und die Xcode-Befehlszeilentools) | `dist/TinyPlayer.app` und `dist/TinyPlayer-<version>-macos-<arch>.dmg` (etwa 32 MB; öffnen und TinyPlayer in „Programme“ ziehen). Mit `SIGN_IDENTITY` und `NOTARY_PROFILE` wird signiert und notarisiert |

Die niedrigste macOS-Version, auf der das Paket läuft, hängt von seinen Bibliotheken ab; das Skript trägt sie in `Info.plist` ein. Mit dem libmpv von Homebrew ist das meist die Systemversion des Rechners, auf dem gebaut wurde.

Standardmäßig signiert das macOS-Skript nur ad hoc, was auf dem eigenen Mac problemlos läuft. Wer das Paket von dir bekommt, sieht es beim ersten Mal blockiert: einmal öffnen, dann in Systemeinstellungen → Datenschutz & Sicherheit auf „Dennoch öffnen“ klicken. Ein mit Developer ID signiertes und notarisiertes Paket wird nicht blockiert. Das Paket läuft nur auf der Architektur, auf der es gebaut wurde. Zum Schluss lädt das Skript jede Bibliothek im Paket und bricht ab, wenn eine nicht lädt oder noch von Homebrew abhängt.

GitHub Actions baut die Pakete für Windows x64 und macOS (Apple Silicon), wenn ein `v*`-Tag gepusht oder der Workflow von Hand gestartet wird; sie lassen sich beim jeweiligen Lauf auf der Actions-Seite herunterladen. Ein Tag veröffentlicht sie außerdem unter Releases, zusammen mit dem Quellcode der enthaltenen Drittanbieter-Bibliotheken. Die Pakete sind nicht mit einem kostenpflichtigen Zertifikat signiert, daher können Windows SmartScreen oder macOS sie beim ersten Öffnen blockieren.

Bevor du TinyPlayer weitergibst, lies in [THIRD_PARTY.en.md](THIRD_PARTY.en.md) den Abschnitt zur Lizenz von libmpv (GPL / LGPL).

## Lizenz

Copyright (C) 2026 calabli

TinyPlayer steht unter der [GNU General Public License, Version 3 oder später](LICENSE) (GPL-3.0-or-later) und kommt ohne jede Gewährleistung. Lizenzen von Drittanbietern stehen in [THIRD_PARTY.en.md](THIRD_PARTY.en.md).
