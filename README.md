<p align="center">
  <img src="assets/studypulse.png" alt="StudyPulse icon" width="88">
</p>

<h1 align="center">StudyPulse</h1>

<p align="center">
  <b>See where your study time goes, one day at a time.</b><br>
  Local screen analysis · Pomodoro · Daily focus history · Windows and web
</p>

<p align="center">
  <a href="https://lazuli05.github.io/studytracker/"><b>🌐 Open Web App (No Install)</b></a>
  &nbsp;·&nbsp;
  <a href="https://github.com/Lazuli05/studytracker/releases/latest/download/StudyPulse.exe"><b>⬇ Download StudyPulse.exe</b></a>
  <br>
  <sub>Local browser edition &nbsp;·&nbsp; Windows 10/11 &nbsp;·&nbsp; <a href="https://unscroll.study/#study">Sync and friends on unscroll.study</a></sub>
</p>

<p align="center">
  <img src="docs/study-log.png" alt="StudyPulse dashboard showing a sample study day and weekly history">
</p>
<p align="center"><sub>Demo data.</sub></p>

---

## Highlights

- **Daily log** — Select a bar to revisit a day. Compare today, the week since Monday and the last seven days. The dashboard shares its night landscape, mint controls and responsive layout with [unscroll.study](https://unscroll.study/#study).
- **Focus score** — Study time divided by study plus distracted time. An hour studying and 12 minutes distracted gives 83%. Weekly scores use the total seconds across days, so a short session counts proportionally.
- **Activity timeline** — Review classifications and adjust your rules. A shared window or a visible app can only give an estimate of attention.
- **Pomodoro and Focus Reset** — Pick 15, 25, 50 or a custom number of minutes, listen to brown noise, rain or breeze, or take a guided 90-second or three-minute pause.

### Pick your edition

| Edition | Activity tracking | History |
| --- | --- | --- |
| [StudyPulse Web](https://lazuli05.github.io/studytracker/) | Choose a screen or window in a supported browser | This browser |
| StudyPulse for Windows | Local Rust service with Windows OCR and visible-window analysis | Local SQLite database |
| [Unscroll Study tracker](https://unscroll.study/#study) | Pomodoro or optional screen sharing | Guest log or optional Firebase sync and friends |

The editions have separate histories. For cross-device progress, open **Sync & friends** on Unscroll and save your private study ID. Give friends only the public friend code. The Windows app and standalone web edition do not import or upload their logs to Unscroll.

## How It Works on Windows

```mermaid
flowchart LR
    A[Every 3s Tick] --> B[Visible Windows + Browser URLs]
    B --> C[Fullscreen Capture + 64x36 Diff]
    C -- static --> D[Reuse Cached OCR]
    C -- changed --> E[Windows.Media.Ocr + Local CV]
    D --> F[Combine: Distracted > Studying > Neutral]
    E --> F
    F --> G[(Local SQLite)]
    G --> H[WebSocket -> Browser Tab]
```

---

## Quick Start

For the latest dashboard, open the web edition or build from source. The downloadable executable reflects the last tagged release.

### Option 0 — Pure Browser Web App (No Install, Any OS)
Open **[lazuli05.github.io/studytracker](https://lazuli05.github.io/studytracker/)** in Chrome, Edge, or Firefox (or serve `site/` locally via `python -m http.server 8080 --directory site`). Uses on-device Screen Share (`getDisplayMedia`) + WASM OCR + `localStorage` with zero uploads.

### Option 1 — Portable single `.exe` (Windows, no install)
1. Download [`StudyPulse.exe`](https://github.com/Lazuli05/studytracker/releases/latest/download/StudyPulse.exe) and place it in any folder.
2. Run it—your browser opens `http://127.0.0.1:18420/`. History is stored beside the exe in `data/studypulse.db`.
3. Close the browser tab for > 5 seconds whenever you're done and `StudyPulse.exe` exits automatically.

### Option 2 — Install as a Windows app
Clone the repo and run `install.bat` (requires [Rust](https://rustup.rs/), no admin privileges required):

```powershell
git clone https://github.com/Lazuli05/studytracker.git
cd studytracker
.\install.bat
```

This builds the release binary with embedded app icon, installs to `%LOCALAPPDATA%\StudyPulse\StudyPulse.exe`, adds Start Menu & Desktop shortcuts, and registers **StudyPulse** in **Windows Settings → Apps → Installed apps** (with a one-click uninstaller).

### Option 3 — Build from source

```powershell
cargo test
cargo build --release
.\target\release\StudyPulse.exe
```

### CLI Options
- `--port 18420` — preferred localhost port (falls back to a free port if occupied)
- `--no-open` — start backend without launching the browser
- `--no-auto-shutdown` — keep running even after closing all dashboard tabs
- `--db <path>` — override SQLite database location

---

## Project Layout

| Path | Description |
|---|---|
| `src/main.rs` | CLI parsing, startup lifecycle, browser launch, and auto-shutdown coordinator |
| `src/tracker.rs` | 3-second polling loop, Pomodoro state, and 4-minute AFK detection/backfill |
| `src/win_inspect.rs` | Visible window Z-order enumeration (`EnumWindows` / DWM) and UI Automation browser URL reader |
| `src/ocr_cv.rs` | Monitor capture, `64×36` perceptual diff gate, `Windows.Media.Ocr`, and pure-Rust visual heuristics |
| `src/classifier.rs` | Activity classification, split-screen combination rules, game detection, and user overrides |
| `src/storage.rs` | Embedded SQLite (`rusqlite`) schema, daily timelines, overrides, and CSV export |
| `src/server.rs` | `axum` HTTP & WebSocket server serving the dashboard and live updates |
| `web/index.html` | Single-file frontend dashboard embedded into the native Rust app |
| `site/index.html` | Standalone pure HTML + JS web edition deployed to GitHub Pages (`getDisplayMedia` + WASM OCR + `localStorage`) |
| `.github/workflows/pages.yml` | GitHub Actions workflow deploying `site/` to GitHub Pages |
| `install.bat` / `install.ps1` | Release build and per-user Windows installer (with `uninstall.ps1`) |

---

## Privacy & Data

- The Windows dashboard connects to a local service at `127.0.0.1:18420`. Activity history is stored in SQLite. Treat recorded titles, URLs and text as private.
- The standalone browser edition stores its log and short recognized text excerpts in browser storage. OCR downloads its runtime and language data, then processes frames on the device. Close the share to stop capture.
- Exported CSV files can include activity details. Review them before sharing.
