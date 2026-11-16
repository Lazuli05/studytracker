# Study Tracker

A local study-time tracker for Windows. It watches your screen and (optionally) your webcam, asks a vision model whether you're actually studying, and shows the result on a dashboard:

- **How long you've studied today**, against a daily goal
- **Time distracted on screen**, and which apps or sites took it
- **Time on your phone** and how many times you picked it up
- **How often you left the desk** or **looked away for minutes at a time**
- A timeline of your day and a 7-day trend
- A live view of the last screenshot and webcam frame, with the model's verdict

The browser tab title shows a live status dot and today's study time (`🟢 2:14`), so you can glance at it from any tab.

Classification is done by [Jev](https://typesafe.ai) (TypeSafe AI) through its image input.

## How it works

```
every 5 s ──► tiny 96×54 grayscale thumbnail of screen + webcam (no network)
               │
               ├─ nothing changed?  ──► reuse the last answer (free)
               │
               └─ window switched / mouse moved / screen changed /
                  head moved / 90 s heartbeat
                     │
                     ▼
               800 px screenshot + 400 px webcam frame + window/tab name
                     │
                     ▼
               Jev: screen = studying | distracted | neutral
                    webcam = attentive | phone | looking away | away
                     │
                     ▼
               one label per 5 s sample ──► SQLite (data.db) ──► dashboard
```

The change detection is a few lines of OpenCV on tiny thumbnails, so it costs almost nothing. Jev is only called when something actually changed. While you read a static page it barely calls at all.

Labels are combined in priority order: away from desk › on phone › distracted on screen › looking away › studying › other.

**Idle at the desk counts as phone.** If the webcam sees you at the desk but there's been no keyboard or mouse input for 4 minutes (`idle_phone_seconds`), the tracker assumes you're on your phone. It relabels that whole idle stretch, not just the time after the 4-minute mark. Time already labelled "distracted on screen" (e.g. watching a video) or "away" is left alone. Apps in `always_study_apps` are exempt, so list a lecture-video player or e-reader there if you study without touching the computer.

## Privacy

- Images go to the Jev API **only** when something changes. They are **never written to disk**. The last pair is held in memory so the dashboard's live view can show it, and is dropped when you pause.
- Everything else (labels, app names, window titles) stays in a local `data.db`.
- The dashboard is served only on `127.0.0.1`.
- Pause any time from the dashboard. Pausing also releases the webcam.

## Setup

Requires **Windows** (it reads the focused window via the Win32 API) and **Python 3.10+**.

```bash
git clone <this repo>
cd studytracker
pip install -r requirements.txt
```

Add your Jev API key. Either create `apikey.txt` next to `tracker.py` containing just the key (it's gitignored; see `apikey.example.txt`), or set the `JEV_API_KEY` environment variable.

Then double-click `start.bat`, or run:

```bash
python tracker.py
```

The dashboard opens at <http://127.0.0.1:8765>. Leave the console window open while you study.

Options: `--no-browser` (don't open the dashboard), `--port 8799` (use another port).

The daily study goal defaults to **1 hour**. Click the goal line under your study time on the dashboard to change it. It's saved in your local `data.db`.

## Configuration

Everything lives in `config.json`:

| Setting | Default | What it does |
|---|---|---|
| `study_subjects` | coursework… | Told to Jev so it knows what counts as studying for you |
| `always_study_apps` / `always_distracting_apps` | `[]` | Override by process name, e.g. `["Anki.exe"]`, `["Discord.exe"]` |
| `use_webcam` | `true` | Turn off to track the screen only. "Away" then means no keyboard or mouse input for `input_idle_away_seconds` |
| `idle_phone_seconds` | `240` | At the desk with no input this long → counted as phone (whole stretch) |
| `tick_seconds` | `5` | How often to sample |
| `heartbeat_seconds` | `90` | Re-check even if nothing changed |
| `screen_change_fraction` / `webcam_change_fraction` | `0.004` / `0.02` | How much of the thumbnail must change to trigger a check |
| `mouse_move_pixels` | `40` | Mouse movement that triggers a check |
| `screen_image_max_side` / `webcam_image_max_side` | `800` / `400` | Image size sent to Jev. Jev rejects images with a side under ~300 px |
| `left_desk_min_seconds` / `looked_away_min_seconds` / `phone_min_seconds` | `30` / `60` / `10` | How long an episode must last to be counted |

## Cost

Jev bills images as input tokens (about $0.042 per million). One check is about **5.5k tokens** with the webcam and 3.7k without, so roughly **$0.0002 per check**. If something changes every 5 seconds the whole time, that's about $0.17 per hour. Real use is lower because unchanged samples are free. The dashboard footer shows the estimated spend for the day.

Two things keep it cheap:

1. Each image is referenced only inside the one question that needs it. Jev bills an image again for every question (and for the shared `state`) that mentions it. Splitting the webcam into three yes/no questions cost almost 2× as much.
2. Images are downscaled before sending. Window and tab titles are sent as text, which is much cheaper than relying on the screenshot alone.

## Notes and limitations

- Jev's image input is marked experimental by TypeSafe and needs the `TypeSafe-Danger-Zone-Images: true` header.
- Webcam frames that are completely black (lens covered, camera in use by another app, lights off) are treated as "no webcam".
- Only the monitor your mouse is on is captured.
- Sleep or lock gaps aren't counted as time.

## Files

| File | |
|---|---|
| `tracker.py` | Capture loop, change detection, Jev calls, SQLite storage, dashboard server |
| `dashboard.html` | The dashboard (plain HTML/JS, no build step, no external requests) |
| `config.json` | Settings |
| `apikey.txt` | Your key. **Gitignored, never commit it** |
| `data.db` | Your tracking history. Gitignored |
