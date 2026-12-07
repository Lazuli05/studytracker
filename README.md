<h1 align="center">Study Tracker</h1>

<p align="center">
  <b>Find out how much you <i>actually</i> studied today.</b><br>
  A small Windows app that watches your screen and (if you want) your webcam,<br>
  asks a vision model what you're doing, and keeps an honest tally of your day.
</p>

<p align="center">
  <a href="https://github.com/Lazuli05/studytracker/releases/latest/download/StudyTracker.exe"><b>⬇ Download StudyTracker.exe</b></a>
  &nbsp;·&nbsp; Windows 10 / 11 &nbsp;·&nbsp; no install, no server, no browser
</p>

<img alt="The Study Tracker window: a glowing ring showing 3:20 studied today, what you're doing right now with a screenshot, today's distractions, phone time and breaks, the last 7 days, a timeline of the day and a control bar" src="docs/app.png">
<p align="center"><sub>Demo data.</sub></p>

## Get started

1. **Download** [`StudyTracker.exe`](https://github.com/Lazuli05/studytracker/releases/latest/download/StudyTracker.exe) and put it anywhere, e.g. your Desktop. It's one file; there's nothing to install.
2. **Run it.** Windows may warn that the app is from an unknown publisher, because it isn't code-signed. Click *More info → Run anyway*.
3. **Paste your API key.** The first time it opens, Settings asks for a [Jev](https://typesafe.ai) API key from TypeSafe AI. You can change it later with the settings button at the bottom right.
4. **Study.** Leave it running. Closing the window sends it to the system tray, where it keeps tracking.

<p align="center"><img alt="Settings window with the API key field, webcam switch, study subjects, idle time and app rules" src="docs/settings.png" width="520"></p>

## Using it

| | |
|---|---|
| **Webcam** | The **WEBCAM** button in the bottom bar (lit when on), and in the tray menu. **On:** it can tell when you're on your phone, looking away or gone. **Off:** it tracks the screen only and uses keyboard / mouse idle time to tell when you're away. The camera is released as soon as you switch it off. |
| **Pause** | The round button in the middle of the bottom bar. Stops tracking and releases the webcam. Use it for breaks you don't want counted. |
| **Goal** | The ring fills up as you study. Click it to change your daily goal, which defaults to 1 hour. |
| **Other days** | Use **‹ ›** next to *Today*, or click a bar in *Last 7 days*. |
| **Status at a glance** | The window title and tray icon show a coloured dot and today's study time, e.g. **`🟢 2:14`**. |
| **Tray** | Right-click the dot to open, pause, switch the webcam, open Settings, or quit. |
| **Start with Windows** | Tick it in Settings and it starts quietly in the tray when you sign in. |

## What it tracks

| | Label | Counted when |
|---|---|---|
| 🟦 | **Studying** | Study material is on screen and you're paying attention |
| 🟧 | **Distracted** | Social media, videos, games and other off-task apps or sites are on screen |
| 🟩 | **On phone** | The webcam sees you on your phone, *or* you're at the desk but haven't touched the keyboard or mouse for 4 minutes |
| 🟨 | **Away from desk** | Nobody in front of the webcam (or, with the webcam off, no input for 4 minutes) |
| 🟪 | **Looking away** | At the desk but turned away, talking, or resting your head |
| ⬜ | **Other / idle** | Desktop, file explorer, settings and similar |

It also counts **phone pickups**, **times you left the desk** and **times you looked away for a minute or more**, and lists the apps that distracted you most.

You decide what "studying" means. Describe your subjects in Settings, and pin apps that should always count one way, e.g. `Anki.exe` as studying or `Discord.exe` as distracted.

## How it works

```mermaid
flowchart TD
    A[Sample every 5 s] --> B{Changed?}
    B -- no --> C[Reuse last answer]
    B -- yes --> D[Ask Jev]
    C --> E[Label the sample]
    D --> E
    E --> F[(Local history)]
    F --> G[App window]
```

- **Sample:** every 5 seconds the app takes tiny 96×54 grayscale thumbnails of the screen and webcam. This happens locally and costs nothing.
- **Changed?** A check is triggered by a window switch, mouse movement, a change on screen, head movement, or a 90-second heartbeat. While you read a static page it barely calls Jev at all.
- **Ask Jev:** sends an 800 px screenshot, a 400 px webcam frame and the name of the focused window / browser tab. Jev answers *studying · distracted · neutral* for the screen and *attentive · phone · looking away · away* for the webcam. Click **How Jev classified it** in the live view to see the confidence of each answer.
- **Answers are combined by priority:** away › on phone › distracted › looking away › studying › other.
- **Idle at the desk counts as phone.** If the webcam sees you but there's been no input for 4 minutes, the whole idle stretch becomes phone time. Apps you marked as *always studying* are exempt, so add your lecture-video player or e-reader there if you study hands-off.

## Privacy

- Images go to the Jev API **only when something changes**, and are **never written to disk**. The latest pair is kept in memory for the live view and dropped when you pause.
- Your API key, settings and history stay on your PC in `%APPDATA%\StudyTracker`. **Settings → Open data folder** takes you there; delete the folder to wipe everything.
- The app opens no ports and talks to nothing but the Jev API.

## Cost

Jev bills images as input tokens at about **$0.042 per million**. One check is about 5.5k tokens with the webcam and 3.7k without, so roughly **$0.0002 per check**. Even if something changed every 5 seconds all hour, that's about **$0.17 per hour**; real use is lower. The bottom of the window shows the day's estimated spend.

It stays cheap because each image is referenced in only one question (Jev bills an image again for every question that mentions it), and because the window and tab name are sent as text, so the screenshot can stay small.

## Build it yourself

You need Python 3.10+.

```bat
git clone https://github.com/Lazuli05/studytracker.git
cd studytracker
build.bat
```

That produces `dist\StudyTracker.exe`. To run from source instead: `pip install -r requirements.txt`, then `python app.py`.

| File | What it is |
|---|---|
| `app.py` | The window, charts, tray icon and Settings (PySide6) |
| `core.py` | Capture loop, change detection, Jev calls and SQLite history |
| `build.bat` | Builds the single-file exe with PyInstaller |
| `assets/icon.ico` | App icon, generated by `tools/make_icon.py` |
| `assets/fonts/` | [Michroma](https://fonts.google.com/specimen/Michroma) and [Exo 2](https://fonts.google.com/specimen/Exo+2), both under the SIL Open Font License |

<details>
<summary><b>Advanced settings</b></summary>

`%APPDATA%\StudyTracker\config.json` holds only what you changed. Add any of these keys to fine-tune, then restart the app:

| Setting | Default | What it does |
|---|---|---|
| `tick_seconds` | `5` | How often to sample |
| `heartbeat_seconds` | `90` | Re-check even if nothing changed |
| `screen_change_fraction` / `webcam_change_fraction` | `0.004` / `0.02` | How much of a thumbnail must change to trigger a check |
| `mouse_move_pixels` | `40` | Mouse movement that triggers a check |
| `input_idle_away_seconds` | `240` | Webcam off: no input for this long → away |
| `screen_image_max_side` / `webcam_image_max_side` | `800` / `400` | Image size sent to Jev (it rejects images under about 300 px on a side) |
| `left_desk_min_seconds` / `looked_away_min_seconds` / `phone_min_seconds` | `30` / `60` / `10` | How long an episode must last to be counted |

The `JEV_API_KEY` environment variable, if set, overrides the key from Settings.
</details>

## Limitations

- **Windows only.** It reads the focused window through the Win32 API.
- **One monitor.** Only the monitor your mouse is on is captured.
- **Experimental image input.** Jev's image input is marked experimental by TypeSafe.
- **Webcam hiccups.** A completely black frame (lens covered, camera busy in another app, lights off) is treated as "no webcam" for that sample.
- **Sleep isn't counted.** Time while the PC is asleep or locked isn't tracked.
- **Unsigned exe.** SmartScreen may warn the first time you run it. You can build it yourself from source if you prefer.
