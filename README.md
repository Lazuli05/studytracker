<p align="center">
  <img src="assets/studypulse.png" alt="StudyPulse icon" width="88">
</p>

<h1 align="center">StudyPulse</h1>

<p align="center">
  <b>A local, ultra-lightweight study tracker that actually reads what's on your screen.</b><br>
  Rust backend &amp; local CV/OCR · Web dashboard · 0% GPU · Exits automatically 5s after closing the tab.
</p>

<p align="center">
  <a href="https://lazuli05.github.io/studytracker/"><b>🌐 Open Web App (No Install)</b></a>
  &nbsp;·&nbsp;
  <a href="https://github.com/Lazuli05/studytracker/releases/latest/download/StudyPulse.exe"><b>⬇ Download StudyPulse.exe</b></a>
  <br>
  <sub>Pure browser version (100% client-side CV/OCR) &nbsp;·&nbsp; Native Windows 10/11 single exe (~2.8 MB, 0% GPU)</sub>
</p>

<p align="center">
  <img src="docs/dashboard.png" alt="StudyPulse live dashboard showing the daily focus ring, live screen activity, Pomodoro timer, timeline, app breakdown, and recent activity">
</p>
<p align="center"><sub>Demo data.</sub></p>

---

## Highlights

- **Single local Rust binary**: Runs completely offline (~2.8 MB, ~16–30 MB RAM, < 0.5% CPU, **0% GPU**—never wakes a laptop dGPU) instead of relying on cloud vision APIs or naive `.exe`-name guessing.
- **Web-tab-only lifecycle**: Launches on `127.0.0.1:18420` and opens a browser dashboard connected over WebSocket. Close the tab for more than 5 seconds and the backend flushes SQLite and exits cleanly; refresh (`Ctrl+R`) or reopen (`Ctrl+Shift+T`) within 5 seconds to reconnect seamlessly.
- **Fullscreen multi-window awareness**: Captures the active monitor (cropping top browser tab bars so inactive tabs never leak) and inspects all unoccluded visible windows in Z-order (`EnumWindows` + `DwmGetWindowAttribute`):
  - `distracted + studying` → **Distracted**
  - `distracted + neutral` → **Distracted**
  - `studying + neutral` → **Studying**
- **Native Windows OCR + fast local CV**:
  - Reads browser URLs via **Windows UI Automation (`IUIAutomation`)** across Firefox, Chrome, Edge, Brave, Arc, Opera, and Vivaldi.
  - Uses built-in **Windows.Media.Ocr** (~15–40 ms on CPU) gated by a `64×36` perceptual thumbnail diff so static PDFs and notes use ~0% CPU.
  - Runs pure-Rust visual layout analysis (color saturation, bimodal document contrast, axis-aligned edges, central motion) alongside universal PC game install-path detection (`Steam`, `Epic Games`, `Riot`, `XboxGames`, `GOG`, etc.).
- **One-click retroactive overrides**: Pin any app or website as **Studying** or **Distraction** and immediately reclassify all matching sessions from your day.
- **Honest 4-minute mouse-idle AFK**: Tracks mouse movement and clicks; crossing 4 minutes of inactivity marks you **AFK** and retroactively converts the preceding 4-minute stretch so walking away never inflates study time.
- **Built-in Pomodoro timer, Brown Noise & Focus Reset**: Synced `15/3`, `25/5`, and `50/10` presets where **Break** minutes count distractions as **Neutral**, procedural Web Audio brown noise, plus a guided **Focus Reset** protocol (**Quick · 90s** or **Full · 3 min**) to pull out of doomscrolling and drop straight into a Focus block.
- **Pure-browser Web Edition (GitHub Pages)**: [Try StudyPulse Web](https://lazuli05.github.io/studytracker/) with the exact same interface running 100% client-side (`site/index.html`) using `getDisplayMedia`, local visual CV, lazy on-device Tesseract.js (WASM) OCR, and `localStorage`—zero servers, zero uploads.

<p align="center">
  <img src="docs/focus-reset.png" alt="Focus Reset guided protocol showing cyclic physiological sighs with animated breathing halo" width="49%">
  <img src="docs/settings.png" alt="Clean Settings sheet with daily goal presets, custom topics, app/site overrides, and preferences" width="49%">
</p>

### Focus Reset Protocol (Research Basis)
1. **Clear the Loop** — Put your phone out of arm's reach and close feed tabs (*Ward et al., 2017, J. Assoc. Consumer Research*).
2. **6 Cyclic Physiological Sighs (60s)** — Double nasal inhale + long slow exhale to engage vagal braking (*Balban, Huberman & Spiegel, 2023, Cell Reports Medicine*).
3. **Sensory Buffer (45s)** — Eyes-closed, zero-stimulation pause with a soft completion chime to clear attention residue (*Leroy, 2009*; *Kaplan Attention Restoration Theory*).
4. **Quiet-Eye Visual Anchor (45s)** — Steady gaze fixation to settle rapid scan-and-shift eye movements (*Vickers, 1996–2016*).
5. **Implementation Intention** — Name one concrete 2-minute first step and launch a Focus block (*Gollwitzer, 1999, American Psychologist*).

---

## How It Works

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

- **100% offline & local**: Binds strictly to `127.0.0.1` and makes zero outbound network requests.
- **No screenshots on disk**: Screen captures live briefly in memory for OCR/CV and the live preview, and are immediately cleared when paused.
- **Portable SQLite database**: Export any day as CSV from Settings, or delete `data/studypulse.db` to wipe everything.
