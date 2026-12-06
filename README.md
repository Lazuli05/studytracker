<h1 align="center">Study Tracker</h1>

<p align="center">
  <b>Find out how much you <i>actually</i> studied today.</b><br>
  A small Windows app that watches your screen and (optionally) your webcam,<br>
  asks a vision model what you're doing, and turns it into an honest dashboard.<br>One <code>.exe</code>, no server, no browser.
</p>

<p align="center">
  <img alt="Windows" src="https://img.shields.io/badge/platform-Windows-0078D4">
  <img alt="Single exe" src="https://img.shields.io/badge/app-single%20.exe-3776AB">
  <img alt="Runs locally" src="https://img.shields.io/badge/data-stays%20local-2a78d6">
  <img alt="About $0.17/hour" src="https://img.shields.io/badge/cost-~%240.17%2Fhour-1baf7a">
</p>

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/app-dark.png">
  <img alt="Study Tracker dashboard showing 3h 20m studied today, a breakdown of the day, a timeline, top distractions, a 7-day trend and a live view" src="docs/app-light.png">
</picture>
<p align="center"><sub>The app with demo data. It follows the Windows light/dark setting.</sub></p>

## What it tracks

| | Label | Counted when |
|---|---|---|
| 🟦 | **Studying** | Study material is on screen and you're paying attention |
| 🟧 | **Distracted** | Social media, videos, games and other off-task apps or sites are on screen |
| 🟩 | **On phone** | The webcam sees you using your phone, *or* you're at the desk but haven't touched the keyboard or mouse for 4 minutes |
| 🟨 | **Away from desk** | Nobody is in front of the webcam (or, without a webcam, no input for 4 minutes) |
| 🟪 | **Looking away** | You're at the desk but turned away, talking, or resting your head |
| ⬜ | **Other / idle** | Desktop, file explorer, settings and similar |

On top of the totals, the dashboard counts **phone pickups**, **times you left the desk** and **times you looked away for a minute or more**. It also shows which apps distracted you most and a 7-day trend against your **daily goal**. Click the goal to change it; it defaults to 1 hour. Use **‹ ›** next to *Today* to look back at earlier days, or click a bar in the 7-day chart.

The window title and the tray icon double as a status bar: a coloured dot and today's study time, e.g. **`🟢 2:14`**. Closing the window keeps tracking in the system tray; right-click the tray icon to pause or quit.

## Quick start

You need **Windows 10 or 11** and a [Jev](https://typesafe.ai) API key from TypeSafe AI.

1. Build `StudyTracker.exe` (see below), or grab it from a release if there is one.
2. Run it. On first launch the **Settings** window asks for your API key.
3. Study. Close the window to send it to the tray; it keeps tracking until you **Quit** from the tray menu.

Tick **Start Study Tracker when I sign in to Windows** in Settings to have it start minimized in the tray every day.

### Build the exe

You need Python 3.10+.

```bat
git clone https://github.com/Lazuli05/studytracker.git
cd studytracker
build.bat
```

The result is `dist\StudyTracker.exe`, a single file you can copy anywhere. To run from source instead: `pip install -r requirements.txt` then `python app.py`.

## How it works

```mermaid
flowchart TD
    A[Sample every 5 s] --> B{Changed?}
    B -- no --> C[Reuse last answer]
    B -- yes --> D[Ask Jev]
    C --> E[Label the sample]
    D --> E
    E --> F[(data.db)]
    F --> G[App window]
```

- **Sample:** every 5 seconds the tracker takes tiny 96×54 grayscale thumbnails of the screen and webcam. This happens locally and costs nothing.
- **Changed?** A check is triggered by a window switch, mouse movement, a change on screen, head movement, or a 90-second heartbeat.
- **Ask Jev:** sends an 800 px screenshot, a 400 px webcam frame and the focused window / browser tab name. Jev answers *studying · distracted · neutral* for the screen and *attentive · phone · looking away · away* for the webcam.
- **Change detection keeps it cheap.** Comparing two tiny thumbnails costs almost nothing, so Jev is only called when something actually changed. While you read a static page it barely calls at all.
- **Answers are combined by priority:** away › on phone › distracted › looking away › studying › other.
- **Idle at the desk counts as phone.** If the webcam sees you but there's been no keyboard or mouse input for 4 minutes, the whole idle stretch is relabelled as phone time. Time already marked distracted or away keeps its label. Apps in `always_study_apps` are exempt, so add your lecture-video player or e-reader there if you study hands-off.

## Privacy

- Images go to the Jev API **only when something changes**, and are **never written to disk**. The last pair is kept in memory for the live view and dropped when you pause.
- Everything else (labels, app names, window titles) stays on your machine in `%APPDATA%\StudyTracker\data.db`.
- The app opens no ports and talks to nothing but the Jev API.
- Pausing also releases the webcam. The webcam is optional: untick it in Settings.

## Cost

Jev bills images as input tokens at about **$0.042 per million**. One check is about 5.5k tokens with the webcam and 3.7k without, so roughly **$0.0002 per check**. If something changed every 5 seconds the whole time, that's about **$0.17 per hour**; real use is lower because unchanged samples are free. The footer of the window shows the day's estimated spend.

Two things keep it cheap:

1. **Each image is referenced only inside the one question that needs it.** Jev bills an image again for every question (and the shared `state`) that mentions it. Asking about the webcam as three yes/no questions cost almost twice as much as one multiple-choice question.
2. **Images are small, and text does the heavy lifting.** The focused app and browser tab name are sent as text, so the screenshot only needs to be 800 px wide.

## Configuration

The common settings (API key, webcam, what counts as studying, idle → phone minutes, always-study / always-distracting apps, start with Windows) are in the **Settings** window. Everything lives in `%APPDATA%\StudyTracker\`: `config.json`, `apikey.txt` and `data.db`. Settings → *Open data folder* takes you there. `config.json` only holds what you changed; add any of these keys to tune more:

| Setting | Default | What it does |
|---|---|---|
| `study_subjects` | coursework… | Tells Jev what counts as studying for you |
| `always_study_apps` / `always_distracting_apps` | `[]` | Force a label by process name, e.g. `["Anki.exe"]`, `["Discord.exe"]` |
| `use_webcam` | `true` | Set to `false` to track the screen only |
| `idle_phone_seconds` | `240` | At the desk with no input for this long → counted as phone |
| `input_idle_away_seconds` | `240` | Without a webcam: no input for this long → counted as away |
| `tick_seconds` | `5` | How often to sample |
| `heartbeat_seconds` | `90` | Re-check even if nothing changed |
| `screen_change_fraction` / `webcam_change_fraction` | `0.004` / `0.02` | How much of a thumbnail must change to trigger a check |
| `mouse_move_pixels` | `40` | Mouse movement that triggers a check |
| `screen_image_max_side` / `webcam_image_max_side` | `800` / `400` | Image size sent to Jev (Jev rejects images under about 300 px on a side) |
| `left_desk_min_seconds` / `looked_away_min_seconds` / `phone_min_seconds` | `30` / `60` / `10` | How long an episode must last to be counted |

## Limitations

- **Windows only.** It reads the focused window through the Win32 API.
- **One monitor.** Only the monitor your mouse is on is captured.
- **Experimental image input.** Jev's image input is marked experimental by TypeSafe and needs the `TypeSafe-Danger-Zone-Images: true` header.
- **Webcam failures.** A completely black webcam frame (lens covered, camera in use by another app, lights off) is treated as "no webcam".
- **No credit for sleep.** Time while the PC is asleep or locked isn't counted.

## Project layout

| File | What it is |
|---|---|
| `app.py` | The window, charts, tray icon and Settings dialog (PySide6) |
| `core.py` | Capture loop, change detection, Jev calls and SQLite storage |
| `build.bat` | Builds `dist\StudyTracker.exe` with PyInstaller |
| `assets/icon.ico` | App icon, made by `tools/make_icon.py` |

You can also set the `JEV_API_KEY` environment variable instead of entering the key in Settings.
