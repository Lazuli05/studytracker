<p align="center">
  <img src="assets/studypulse.png" alt="StudyPulse icon" width="88">
</p>

<h1 align="center">StudyPulse</h1>

<p align="center">
  <b>A local, ultra-lightweight study tracker that actually reads what's on your screen.</b><br>
  Written in Rust · Web-tab interface only · 0% GPU · Closes automatically 5s after you close the tab.
</p>

<p align="center">
  <a href="https://github.com/Lazuli05/studytracker/releases/latest/download/StudyPulse.exe"><b>⬇ Download StudyPulse.exe</b></a>
  &nbsp;·&nbsp; Windows 10 / 11 &nbsp;·&nbsp; ~2.8 MB single exe &nbsp;·&nbsp; 100% local, no API keys
</p>

<p align="center">
  <img src="docs/dashboard.png" alt="StudyPulse live dashboard showing the daily focus ring, live screen activity, Pomodoro timer, timeline, app breakdown, and recent activity">
</p>
<p align="center"><sub>Demo data.</sub></p>

---

## Why StudyPulse?

Most study trackers either rely on cloud vision APIs (cost + privacy trade-offs) or blindly guess from `.exe` names (calling a YouTube lecture "distracted" or an open browser tab "studying").

**StudyPulse** runs **100% locally in a single Rust binary** (~2.8 MB, ~16–30 MB RAM, < 0.5% CPU, **0% GPU**—never wakes up your laptop dGPU) using native Windows APIs:

- **Web-tab-only lifecycle**: Launches on `127.0.0.1:18420` and opens a browser tab. Uses a persistent WebSocket with server-side keepalive pings so background tabs never drop while you work. Close the tab for **more than 5 seconds** and the backend flushes SQLite and exits cleanly on its own. Refresh (`Ctrl+R`) or reopen (`Ctrl+Shift+T`) within 5 seconds to reconnect seamlessly.
- **Fullscreen multi-window awareness**: Captures the full active monitor (cropping top browser tab bars so inactive tabs never leak) and inspects all unoccluded visible windows in Z-order (`EnumWindows` + `DwmGetWindowAttribute`).
  - `distracted + studying` → **Distracted**
  - `distracted + neutral` → **Distracted**
  - `studying + neutral` → **Studying**
- **Native Windows OCR + Fast Local CV**:
  - Reads browser URLs via **Windows UI Automation (`IUIAutomation`)** across Firefox, Chrome, Edge, Brave, Arc, Opera, and Vivaldi.
  - Uses built-in **Windows.Media.Ocr** (~15–40 ms on CPU) gated by a `64×36` perceptual thumbnail diff so static PDFs/notes use ~0% CPU.
  - Runs fast pure-Rust visual layout analysis (color saturation, bimodal document contrast, axis-aligned edges, central motion) alongside universal PC game install-path detection (`Steam`, `Epic Games`, `Riot`, `XboxGames`, `GOG`, etc.).
- **User-driven overrides**: General-purpose out of the box—one click on **Studying** / **Distraction** pins any app or website (`Claude Desktop` vs `Claude (Web)`, `youtube.com`, `BeamNG.drive`, etc.) and **retroactively updates** all matching sessions from your day immediately.
- **Honest 4-minute mouse-idle AFK**: Explicitly tracks mouse movement and clicks; crossing 4 minutes of inactivity marks you **AFK** and retroactively converts the preceding 4-minute inactive stretch so walking away never adds fake study time.
- **Built-in Pomodoro Timer**: `15/3`, `25/5`, and `50/10` presets synced in the Rust backend. During **Break** minutes, distractions automatically count as **Neutral** so you can browse freely without tanking your Focus Score.
- **Guided "Focus Reset" Protocol**: Click **Focus Reset** when you've been scrolling Reels/Shorts and can't hold attention for 30 seconds. Walks you through a ~3-minute, 5-step protocol grounded in peer-reviewed research, then drops you straight into a Focus Pomodoro.

<p align="center">
  <img src="docs/focus-reset.png" alt="Focus Reset guided protocol showing cyclic physiological sighs with animated breathing halo" width="49%">
  <img src="docs/settings.png" alt="Clean Settings sheet with daily goal presets, custom topics, app/site overrides, and preferences" width="49%">
</p>

### Focus Reset Protocol (Research Basis)
1. **Clear the Loop** — Put your phone out of arm's reach and close feed tabs (*Ward et al., 2017, J. Assoc. Consumer Research* — even a silent phone on your desk measurably reduces working memory capacity).
2. **6 Cyclic Physiological Sighs (60s)** — Double nasal inhale + long slow exhale to engage vagal braking and rapidly lower autonomic arousal (*Balban, Huberman & Spiegel, 2023, Cell Reports Medicine*).
3. **Sensory Buffer (45s)** — Eyes-closed, zero-stimulation pause with a soft completion chime to clear attention residue (*Leroy, 2009*; *Kaplan Attention Restoration Theory*).
4. **Quiet-Eye Visual Anchor (45s)** — Steady gaze fixation on a calm center dot to settle rapid "scan-and-shift" eye movements and lock top-down fronto-parietal attention (*Vickers, 1996–2016*).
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

## Quick Start

### Option 1 — Portable single `.exe` (no install)
1. Download [`StudyPulse.exe`](https://github.com/Lazuli05/studytracker/releases/latest/download/StudyPulse.exe) and place it in any folder.
2. Run it—your browser opens `http://127.0.0.1:18420/`. History is stored beside the exe in `data/studypulse.db`.
3. Close the browser tab for > 5 seconds whenever you're done and `StudyPulse.exe` exits automatically.

### Option 2 — Install as a Windows App (Start Menu + Desktop + Installed Apps)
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

## CLI Options
- `--port 18420` — preferred localhost port (falls back to a free port if occupied)
- `--no-open` — start backend without launching the browser
- `--no-auto-shutdown` — keep running even after closing all dashboard tabs
- `--db <path>` — override SQLite database location

## Privacy
- **100% offline & local**: Binds strictly to `127.0.0.1` and makes zero outbound network requests.
- **No screenshots on disk**: Screen captures live briefly in memory for OCR/CV and the live preview, and are immediately cleared when paused.
- **Portable SQLite database**: Export any day as CSV from Settings, or delete `data/studypulse.db` to wipe everything.
