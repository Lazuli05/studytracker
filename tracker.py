"""Study tracker: screen + optional webcam, classified by Jev (TypeSafe AI).

Every few seconds it takes a tiny grayscale thumbnail of the screen and webcam
and compares it with the last frames it sent. Only when something actually
changed (window switch, mouse moved, screen content changed, head moved) or a
heartbeat is due does it send full images to Jev. Otherwise the previous
classification carries forward. Images are never written to disk.

Run:  python tracker.py          (dashboard at http://127.0.0.1:8765)
"""
import base64
import ctypes
import ctypes.wintypes as wt
import json
import os
import sqlite3
import sys
import threading
import time
import urllib.error
import urllib.request
import webbrowser
from datetime import datetime, timedelta
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from urllib.parse import parse_qs, urlparse

import cv2
import mss
import numpy as np

HERE = os.path.dirname(os.path.abspath(__file__))
CFG = json.load(open(os.path.join(HERE, "config.json"), encoding="utf-8"))


def load_api_key():
    """JEV_API_KEY env var, else apikey.txt next to this file (gitignored)."""
    key = os.environ.get("JEV_API_KEY", "").strip()
    path = os.path.join(HERE, "apikey.txt")
    if not key and os.path.exists(path):
        key = open(path, encoding="utf-8").read().strip()
    if not key:
        sys.exit("No Jev API key found. Put your key in apikey.txt (see README.md) "
                 "or set the JEV_API_KEY environment variable.")
    return key
DB_PATH = os.path.join(HERE, "data.db")
API_KEY = None  # set in main() from apikey.txt / JEV_API_KEY
LABELS = ["studying", "distracted", "phone", "away", "looking_away", "other"]
IDLE_PHONE_FROM = ("studying", "other", "looking_away")  # labels the idle-at-desk rule may turn into phone

# ---------------------------------------------------------------- Windows bits
user32 = ctypes.windll.user32
kernel32 = ctypes.windll.kernel32
user32.SetProcessDPIAware()


class LASTINPUTINFO(ctypes.Structure):
    _fields_ = [("cbSize", wt.UINT), ("dwTime", wt.DWORD)]


def input_idle_seconds():
    li = LASTINPUTINFO(ctypes.sizeof(LASTINPUTINFO), 0)
    user32.GetLastInputInfo(ctypes.byref(li))
    return (kernel32.GetTickCount() - li.dwTime) / 1000.0


def cursor_pos():
    p = wt.POINT()
    user32.GetCursorPos(ctypes.byref(p))
    return p.x, p.y


def foreground_window():
    hwnd = user32.GetForegroundWindow()
    n = user32.GetWindowTextLengthW(hwnd)
    buf = ctypes.create_unicode_buffer(n + 1)
    user32.GetWindowTextW(hwnd, buf, n + 1)
    pid = wt.DWORD()
    user32.GetWindowThreadProcessId(hwnd, ctypes.byref(pid))
    app = ""
    h = kernel32.OpenProcess(0x1000, False, pid.value)  # QUERY_LIMITED_INFORMATION
    if h:
        size = wt.DWORD(1024)
        pbuf = ctypes.create_unicode_buffer(1024)
        if kernel32.QueryFullProcessImageNameW(h, 0, pbuf, ctypes.byref(size)):
            app = os.path.basename(pbuf.value)
        kernel32.CloseHandle(h)
    return app, buf.value


# ---------------------------------------------------------------- capture
def thumb(gray_or_bgr):
    g = gray_or_bgr if gray_or_bgr.ndim == 2 else cv2.cvtColor(gray_or_bgr, cv2.COLOR_BGR2GRAY)
    g = cv2.resize(g, (96, 54), interpolation=cv2.INTER_AREA)
    return cv2.GaussianBlur(g, (3, 3), 0)


def changed_fraction(a, b, level=18):
    if a is None or b is None or a.shape != b.shape:
        return 1.0
    return float((cv2.absdiff(a, b) > level).mean())


def to_jpeg_b64(bgr, max_side, quality=70):
    """Downscale so the long side is <= max_side. Jev rejects small images ("Invalid image
    dimensions"): 400x300 is accepted, 342x256 is not, so keep the short side >= 300 px."""
    h, w = bgr.shape[:2]
    s = min(1.0, max(max_side / max(h, w), 300 / min(h, w)))
    if s < 1:
        bgr = cv2.resize(bgr, (int(w * s), int(h * s)), interpolation=cv2.INTER_AREA)
    ok, j = cv2.imencode(".jpg", bgr, [cv2.IMWRITE_JPEG_QUALITY, quality])
    return base64.b64encode(j.tobytes()).decode()


class Screen:
    def __init__(self):
        self.sct = mss.MSS() if hasattr(mss, "MSS") else mss.mss()

    def grab(self):
        """Grab the monitor the cursor is on (BGR)."""
        x, y = cursor_pos()
        mon = self.sct.monitors[1]
        for m in self.sct.monitors[1:]:
            if m["left"] <= x < m["left"] + m["width"] and m["top"] <= y < m["top"] + m["height"]:
                mon = m
                break
        img = np.asarray(self.sct.grab(mon))  # BGRA
        return cv2.cvtColor(img, cv2.COLOR_BGRA2BGR)


class Webcam:
    def __init__(self, index):
        self.index = index
        self.cap = None

    def grab(self):
        if self.cap is None or not self.cap.isOpened():
            self.cap = cv2.VideoCapture(self.index, cv2.CAP_DSHOW)
            self.cap.set(cv2.CAP_PROP_FRAME_WIDTH, 640)
            self.cap.set(cv2.CAP_PROP_FRAME_HEIGHT, 480)
            for _ in range(5):  # let exposure settle
                self.cap.read()
        for _ in range(3):  # drop buffered (stale) frames
            self.cap.grab()
        ok, frame = self.cap.read()
        if not ok:
            self.release()
            return None
        if frame.mean() < 8:  # black: lens covered, camera held by another app, or lights off
            return None
        return frame

    def release(self):
        if self.cap is not None:
            self.cap.release()
        self.cap = None


# ---------------------------------------------------------------- Jev
BROWSERS = {"firefox.exe": "Mozilla Firefox", "chrome.exe": "Google Chrome", "msedge.exe": "Microsoft Edge",
            "brave.exe": "Brave", "opera.exe": "Opera", "vivaldi.exe": "Vivaldi", "zen.exe": "Zen Browser"}


def describe_window(app, title):
    """Split a browser window title into its tab name, e.g. 'Calculus - Khan Academy — Mozilla Firefox'."""
    lines = [f"Focused app: {app or 'unknown'}"]
    browser = BROWSERS.get((app or "").lower())
    if browser:
        tab = title
        for sep in (" — ", " - "):  # Firefox uses an em dash, Chromium browsers a hyphen
            head, _, tail = title.rpartition(sep)
            if head and browser.split()[-1] in tail:
                tab = head
                break
        lines.append(f"Browser: {browser}")
        lines.append(f"Active browser tab: {tab or '(new tab)'}")
    else:
        lines.append(f"Focused window: {title or '(none)'}")
    return "\n".join(lines)


def ask_jev(screen_b64, cam_b64, app, title):
    assets = {"screen": {"type": "image", "format": "jpeg", "data_base64": screen_b64}}
    state = (
        f"A student is being monitored by a study tracker.\n"
        f"What they are supposed to be studying: {CFG['study_subjects']}.\n"
        f"{describe_window(app, title)}"
    )
    # Images are referenced ONLY inside the question that needs them: a reference in `state`
    # (or in several questions) is billed again for each question. Measured: 4.3k tokens
    # this way vs 9.7k with refs in state and three separate webcam questions.
    questions = {
        "screen": {
            "type": "choice",
            "instructions": "Judging from the screenshot `screen` of the active monitor and the focused window above, what is the student doing on the computer right now?",
            "criteria": {
                "studying": "Study work: notes, textbooks, PDFs, lecture videos, course sites, documents/essays, coding or problem sets, flashcards, research, AI chats about study topics.",
                "distracted": "Not study: social media, entertainment video or streams, games, shopping, memes, unrelated news, chatting about non-study things, unrelated browsing.",
                "neutral": "Ambiguous or idle: desktop, file explorer, settings, lock screen, music player only, loading page.",
            },
        }
    }
    if cam_b64:
        assets["cam"] = {"type": "image", "format": "jpeg", "data_base64": cam_b64}
        questions["cam"] = {
            "type": "choice",
            "instructions": "In the webcam photo `cam` of the student's desk, what is the student doing?",
            "criteria": {
                "attentive": "At the desk with attention on the screen or study materials (notes, book, keyboard).",
                "phone": "At the desk but holding, looking at, or using a smartphone.",
                "looking_away": "At the desk but head turned away, looking around the room, talking to someone, eyes closed, or head down resting.",
                "away": "Nobody at the desk: empty chair or empty room.",
            },
        }
    body = json.dumps({"model": CFG["jev_model"], "state": state,
                       "questions": questions, "assets": assets}).encode()
    req = urllib.request.Request(CFG["jev_url"], body, {
        "Authorization": "Bearer " + API_KEY,
        "Content-Type": "application/json",
        "TypeSafe-Danger-Zone-Images": "true",
    })
    with urllib.request.urlopen(req, timeout=30) as r:
        return json.loads(r.read().decode())


def decide(screen, cam):
    """Combine Jev answers into one label for this tick."""
    if cam == "away":
        return "away"
    if cam == "phone":
        return "phone"
    if screen == "distracted":
        return "distracted"
    if cam == "looking_away":
        return "looking_away"
    if screen == "studying":
        return "studying"
    return "other"


# ---------------------------------------------------------------- storage
def db():
    c = sqlite3.connect(DB_PATH, check_same_thread=False)
    c.execute("""CREATE TABLE IF NOT EXISTS ticks(
        ts REAL, dur REAL, label TEXT, screen TEXT, present REAL, phone REAL,
        looking REAL, app TEXT, title TEXT, sent INTEGER, reason TEXT, tokens INTEGER)""")
    c.execute("CREATE INDEX IF NOT EXISTS ticks_ts ON ticks(ts)")
    c.execute("CREATE TABLE IF NOT EXISTS settings(key TEXT PRIMARY KEY, value TEXT)")
    return c


def get_goal_secs():
    """Daily goal set from the dashboard; falls back to config, then 1 hour."""
    with DB_LOCK:
        row = CONN.execute("SELECT value FROM settings WHERE key='daily_goal_secs'").fetchone()
    return float(row[0]) if row else CFG.get("daily_goal_hours", 1) * 3600


def set_goal_secs(secs):
    secs = max(15 * 60, min(16 * 3600, float(secs)))
    with DB_LOCK:
        CONN.execute("INSERT OR REPLACE INTO settings VALUES('daily_goal_secs', ?)", (str(secs),))
        CONN.commit()
    return secs


DB_LOCK = threading.Lock()
CONN = db()
STATUS = {"paused": False, "last": None, "error": None, "calls": 0, "skipped": 0,
          "webcam": CFG["use_webcam"], "started": time.time(), "last_check": None}
LAST_FRAMES = {"screen": None, "cam": None}


# ---------------------------------------------------------------- main loop
def tracker_loop():
    screen = Screen()
    cam = Webcam(CFG["webcam_index"]) if CFG["use_webcam"] else None
    last_sent = {"screen": None, "cam": None, "cursor": None, "title": None, "t": 0}
    last_answer = {"screen": "neutral", "cam": None, "present": None, "phone": None, "looking": None}
    last_tick = time.time()
    tick = CFG["tick_seconds"]

    while True:
        t0 = time.time()
        if STATUS["paused"]:
            if cam:
                cam.release()
            LAST_FRAMES.update({"screen": None, "cam": None})
            last_tick = t0
            time.sleep(1)
            continue
        try:
            app, title = foreground_window()
            cur = cursor_pos()
            scr = screen.grab()
            frame = cam.grab() if cam else None
            s_th = thumb(scr)
            c_th = thumb(frame) if frame is not None else None

            reasons = []
            if t0 - last_sent["t"] >= CFG["heartbeat_seconds"]:
                reasons.append("heartbeat")
            if title != last_sent["title"]:
                reasons.append("window")
            if last_sent["cursor"] is None or abs(cur[0] - last_sent["cursor"][0]) + abs(cur[1] - last_sent["cursor"][1]) >= CFG["mouse_move_pixels"]:
                reasons.append("mouse")
            sc = changed_fraction(s_th, last_sent["screen"])
            if sc >= CFG["screen_change_fraction"]:
                reasons.append(f"screen {sc:.1%}")
            if c_th is not None:
                cc = changed_fraction(c_th, last_sent["cam"])
                if cc >= CFG["webcam_change_fraction"]:
                    reasons.append(f"cam {cc:.1%}")

            # Without a webcam, long input idleness is the only "left the desk" signal.
            idle = input_idle_seconds()
            no_cam_away = frame is None and idle >= CFG["input_idle_away_seconds"]

            sent, tokens = 0, 0
            if reasons and not no_cam_away:
                s_b64 = to_jpeg_b64(scr, CFG.get("screen_image_max_side", 800))
                c_b64 = to_jpeg_b64(frame, CFG.get("webcam_image_max_side", 400)) if frame is not None else None
                res = ask_jev(s_b64, c_b64, app, title)
                a = res.get("answers", {})
                # Kept in memory only, for the dashboard's "last check" card.
                LAST_FRAMES.update({"screen": base64.b64decode(s_b64),
                                    "cam": base64.b64decode(c_b64) if c_b64 else None})
                STATUS["last_check"] = {"ts": t0, "answers": a, "app": app, "title": title[:120],
                                        "reasons": reasons, "tokens": res.get("usage", {}).get("input_tokens", 0)}
                cam_a = a.get("cam") or {}
                cp = cam_a.get("probabilities") or {}
                last_answer = {
                    "screen": a.get("screen", {}).get("choice", "neutral"),
                    "cam": cam_a.get("choice"),
                    # derived per-signal probabilities, kept for the DB and the "Right now" card
                    "present": 1 - cp["away"] if cp else None,
                    "phone": cp.get("phone") if cp else None,
                    "looking": 1 - cp["looking_away"] if cp else None,
                }
                tokens = res.get("usage", {}).get("input_tokens", 0) + res.get("usage", {}).get("output_tokens", 0)
                last_sent = {"screen": s_th, "cam": c_th, "cursor": cur, "title": title, "t": t0}
                sent = 1
                STATUS["calls"] += 1
            else:
                STATUS["skipped"] += 1

            label = "away" if no_cam_away else decide(last_answer["screen"], last_answer["cam"])
            app_l = app.lower()
            study_app = app_l in [x.lower() for x in CFG["always_study_apps"]]
            if label in ("studying", "distracted", "other"):
                if study_app:
                    label = "studying"
                elif app_l in [x.lower() for x in CFG["always_distracting_apps"]]:
                    label = "distracted"

            # At the desk (webcam sees you) but no keyboard/mouse input for a while: assume
            # the phone. Screen distractions (e.g. a video) and away keep their own label,
            # and apps listed in always_study_apps (e.g. a lecture player) are exempt.
            idle_phone = (frame is not None and not study_app
                          and label in IDLE_PHONE_FROM and idle >= CFG.get("idle_phone_seconds", 240))
            if idle_phone:
                label = "phone"

            now = time.time()
            dur = min(now - last_tick, tick * 3)  # don't credit sleep/suspend gaps
            last_tick = now
            with DB_LOCK:
                CONN.execute("INSERT INTO ticks VALUES(?,?,?,?,?,?,?,?,?,?,?,?)",
                             (now, dur, label, last_answer["screen"], last_answer["present"],
                              last_answer["phone"], last_answer["looking"], app, title[:300],
                              sent, ",".join(reasons) if sent else "", tokens))
                if idle_phone:  # the whole idle stretch was phone time, not just from now on
                    CONN.execute(f"UPDATE ticks SET label='phone' WHERE ts>? AND ts<? AND label IN "
                                 f"({','.join('?' * len(IDLE_PHONE_FROM))})",
                                 (now - idle, now, *IDLE_PHONE_FROM))
                CONN.commit()
                midnight = datetime.now().replace(hour=0, minute=0, second=0, microsecond=0).timestamp()
                STATUS["study_today"] = CONN.execute(
                    "SELECT COALESCE(SUM(dur),0) FROM ticks WHERE ts>=? AND label='studying'", (midnight,)).fetchone()[0]
            STATUS["last"] = {"ts": now, "label": label, "app": app, "title": title[:120],
                              "idle_phone_secs": idle if idle_phone else 0,
                              "sent": bool(sent), "reasons": reasons if sent else [], **last_answer}
            STATUS["error"] = None
        except urllib.error.HTTPError as e:
            STATUS["error"] = f"Jev HTTP {e.code}: {e.read().decode(errors='replace')[:300]}"
        except Exception as e:  # keep running through transient failures
            STATUS["error"] = f"{type(e).__name__}: {e}"
        if STATUS["error"]:
            print(time.strftime("%H:%M:%S"), STATUS["error"], file=sys.stderr)
        time.sleep(max(0.2, tick - (time.time() - t0)))


# ---------------------------------------------------------------- summary
def runs(rows, labels):
    """Contiguous runs of the given labels -> list of (start, seconds)."""
    out, start, total, prev_ts = [], None, 0.0, None
    for ts, dur, label in rows:
        gap = prev_ts is not None and ts - prev_ts > CFG["tick_seconds"] * 3
        if label in labels and not gap:
            if start is None:
                start, total = ts - dur, 0.0
            total += dur
        else:
            if start is not None:
                out.append((start, total))
            start = None
            if label in labels:
                start, total = ts - dur, dur
        prev_ts = ts
    if start is not None:
        out.append((start, total))
    return out


def summary(day):
    d0 = datetime.strptime(day, "%Y-%m-%d")
    t0, t1 = d0.timestamp(), (d0 + timedelta(days=1)).timestamp()
    with DB_LOCK:
        rows = CONN.execute("SELECT ts,dur,label,app,title,sent,tokens FROM ticks WHERE ts>=? AND ts<? ORDER BY ts",
                            (t0, t1)).fetchall()
    totals = {l: 0.0 for l in LABELS}
    hourly = [{l: 0.0 for l in LABELS} for _ in range(24)]
    apps = {}
    calls = tokens = 0
    for ts, dur, label, app, title, sent, tok in rows:
        totals[label] += dur
        hourly[datetime.fromtimestamp(ts).hour][label] += dur
        calls += sent
        tokens += tok or 0
        if label in ("studying", "distracted"):
            key = (label, app or "unknown")
            apps[key] = apps.get(key, 0) + dur
    # timeline segments (merge consecutive same labels)
    segs = []
    for ts, dur, label, *_ in rows:
        start = ts - dur
        if segs and segs[-1]["label"] == label and start - segs[-1]["end"] < CFG["tick_seconds"] * 3:
            segs[-1]["end"] = ts
        else:
            segs.append({"label": label, "start": start, "end": ts})
    lr = [(r[0], r[1], r[2]) for r in rows]
    left = [r for r in runs(lr, {"away"}) if r[1] >= CFG["left_desk_min_seconds"]]
    look = [r for r in runs(lr, {"looking_away"}) if r[1] >= CFG["looked_away_min_seconds"]]
    phone = [r for r in runs(lr, {"phone"}) if r[1] >= CFG["phone_min_seconds"]]
    top = sorted(([l, a, s] for (l, a), s in apps.items()), key=lambda x: -x[2])
    w0 = (d0 - timedelta(days=6)).timestamp()
    with DB_LOCK:
        per_day = dict(CONN.execute(
            "SELECT date(ts,'unixepoch','localtime'), SUM(dur) FROM ticks "
            "WHERE ts>=? AND ts<? AND label='studying' GROUP BY 1", (w0, t1)).fetchall())
    week = [{"day": (d0 - timedelta(days=i)).strftime("%Y-%m-%d"),
             "secs": per_day.get((d0 - timedelta(days=i)).strftime("%Y-%m-%d"), 0)} for i in range(6, -1, -1)]
    return {
        "day": day, "totals": totals, "hourly": hourly, "segments": segs,
        "left_desk": [{"start": s, "secs": d} for s, d in left],
        "looked_away": [{"start": s, "secs": d} for s, d in look],
        "phone_pickups": [{"start": s, "secs": d} for s, d in phone],
        "top_study": [{"app": a, "secs": s} for l, a, s in top if l == "studying"][:8],
        "top_distract": [{"app": a, "secs": s} for l, a, s in top if l == "distracted"][:8],
        "week": week, "goal_secs": get_goal_secs(),
        "calls": calls, "tokens": tokens, "ticks": len(rows),
        "usd": tokens * CFG.get("usd_per_million_tokens", 0.042) / 1e6,
        "thresholds": {k: CFG[k] for k in ("left_desk_min_seconds", "looked_away_min_seconds", "phone_min_seconds")},
    }


# ---------------------------------------------------------------- web server
class Handler(BaseHTTPRequestHandler):
    def log_message(self, *a):
        pass

    def send(self, code, body, ctype="application/json"):
        b = body if isinstance(body, bytes) else json.dumps(body).encode()
        self.send_response(code)
        self.send_header("Content-Type", ctype)
        self.send_header("Cache-Control", "no-store")
        self.end_headers()
        self.wfile.write(b)

    def do_GET(self):
        u = urlparse(self.path)
        if u.path in ("/", "/index.html"):
            with open(os.path.join(HERE, "dashboard.html"), "rb") as f:
                return self.send(200, f.read(), "text/html; charset=utf-8")
        if u.path == "/api/summary":
            day = parse_qs(u.query).get("day", [datetime.now().strftime("%Y-%m-%d")])[0]
            return self.send(200, summary(day))
        if u.path == "/api/status":
            return self.send(200, STATUS)
        if u.path in ("/api/frame/screen", "/api/frame/cam"):
            img = LAST_FRAMES.get(u.path.rsplit("/", 1)[1])
            return self.send(200, img, "image/jpeg") if img else self.send(404, {"error": "no frame yet"})
        self.send(404, {"error": "not found"})

    def do_POST(self):
        if self.path == "/api/goal":
            try:
                n = int(self.headers.get("Content-Length", 0))
                secs = set_goal_secs(json.loads(self.rfile.read(n) or b"{}")["secs"])
            except (ValueError, KeyError, TypeError):
                return self.send(400, {"error": "send {\"secs\": <number>}"})
            return self.send(200, {"goal_secs": secs})
        if self.path == "/api/pause":
            STATUS["paused"] = True
        elif self.path == "/api/resume":
            STATUS["paused"] = False
        else:
            return self.send(404, {"error": "not found"})
        self.send(200, STATUS)


def main():
    global API_KEY
    API_KEY = load_api_key()
    port = int(sys.argv[sys.argv.index("--port") + 1]) if "--port" in sys.argv else CFG["dashboard_port"]
    srv = ThreadingHTTPServer(("127.0.0.1", port), Handler)
    threading.Thread(target=srv.serve_forever, daemon=True).start()
    url = f"http://127.0.0.1:{port}/"
    print(f"Study tracker running. Dashboard: {url}  (Ctrl+C to stop)")
    if "--no-browser" not in sys.argv:
        webbrowser.open(url)
    try:
        tracker_loop()
    except KeyboardInterrupt:
        print("stopped")


if __name__ == "__main__":
    main()
