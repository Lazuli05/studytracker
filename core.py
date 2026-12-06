"""Tracking engine: capture, change detection, Jev classification and storage.

Every few seconds it takes a tiny grayscale thumbnail of the screen and webcam
and compares it with the last frames it sent. Only when something actually
changed (window switch, mouse moved, screen content changed, head moved) or a
heartbeat is due does it send images to Jev. Otherwise the previous
classification carries forward. Images are never written to disk.
"""
import base64
import ctypes
import ctypes.wintypes as wt
import json
import os
import sqlite3
import threading
import time
import urllib.error
import urllib.request
from datetime import datetime, timedelta
from pathlib import Path

import cv2
import mss
import numpy as np

APP_NAME = "Study Tracker"
APP_DIR = Path(os.environ.get("APPDATA", Path.home())) / "StudyTracker"
DB_PATH = APP_DIR / "data.db"
CONFIG_PATH = APP_DIR / "config.json"
APIKEY_PATH = APP_DIR / "apikey.txt"

LABELS = ["studying", "distracted", "phone", "away", "looking_away", "other"]
NAMES = {"studying": "Studying", "distracted": "Distracted", "phone": "On phone",
         "away": "Away from desk", "looking_away": "Looking away", "other": "Other / idle"}
IDLE_PHONE_FROM = ("studying", "other", "looking_away")  # labels the idle-at-desk rule may turn into phone

DEFAULTS = {
    "jev_url": "https://api.typesafe.ai/v1/systemone",
    "jev_model": "jev-1.14.0",
    "study_subjects": "university coursework: reading lecture notes, textbooks, PDFs, papers, "
                      "writing assignments, coding for class, flashcards, online courses",
    "always_study_apps": [],
    "always_distracting_apps": [],
    "use_webcam": True,
    "webcam_index": 0,
    "screen_image_max_side": 800,
    "webcam_image_max_side": 400,
    "usd_per_million_tokens": 0.042,
    "tick_seconds": 5,
    "heartbeat_seconds": 90,
    "screen_change_fraction": 0.004,
    "webcam_change_fraction": 0.02,
    "mouse_move_pixels": 40,
    "input_idle_away_seconds": 240,
    "idle_phone_seconds": 240,
    "left_desk_min_seconds": 30,
    "looked_away_min_seconds": 60,
    "phone_min_seconds": 10,
}


# ---------------------------------------------------------------- config / key
def load_config():
    cfg = dict(DEFAULTS)
    try:
        cfg.update(json.loads(CONFIG_PATH.read_text(encoding="utf-8")))
    except (OSError, ValueError):
        pass
    return cfg


def save_config(cfg):
    APP_DIR.mkdir(parents=True, exist_ok=True)
    CONFIG_PATH.write_text(json.dumps(cfg, indent=2), encoding="utf-8")


def load_api_key():
    key = os.environ.get("JEV_API_KEY", "").strip()
    if not key and APIKEY_PATH.exists():
        key = APIKEY_PATH.read_text(encoding="utf-8").strip()
    return key or None


def save_api_key(key):
    APP_DIR.mkdir(parents=True, exist_ok=True)
    APIKEY_PATH.write_text(key.strip() + "\n", encoding="utf-8")


# ---------------------------------------------------------------- Windows bits
user32 = ctypes.windll.user32
kernel32 = ctypes.windll.kernel32


class LASTINPUTINFO(ctypes.Structure):
    _fields_ = [("cbSize", wt.UINT), ("dwTime", wt.DWORD)]


def input_idle_seconds():
    li = LASTINPUTINFO(ctypes.sizeof(LASTINPUTINFO), 0)
    user32.GetLastInputInfo(ctypes.byref(li))
    return ((kernel32.GetTickCount() - li.dwTime) & 0xFFFFFFFF) / 1000.0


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
def thumb(img):
    g = img if img.ndim == 2 else cv2.cvtColor(img, cv2.COLOR_BGR2GRAY)
    g = cv2.resize(g, (96, 54), interpolation=cv2.INTER_AREA)
    return cv2.GaussianBlur(g, (3, 3), 0)


def changed_fraction(a, b, level=18):
    if a is None or b is None or a.shape != b.shape:
        return 1.0
    return float((cv2.absdiff(a, b) > level).mean())


def to_jpeg(bgr, max_side, quality=70):
    """Downscale so the long side is <= max_side. Jev rejects small images ("Invalid image
    dimensions"): 400x300 is accepted, 342x256 is not, so keep the short side >= 300 px."""
    h, w = bgr.shape[:2]
    s = min(1.0, max(max_side / max(h, w), 300 / min(h, w)))
    if s < 1:
        bgr = cv2.resize(bgr, (int(w * s), int(h * s)), interpolation=cv2.INTER_AREA)
    return cv2.imencode(".jpg", bgr, [cv2.IMWRITE_JPEG_QUALITY, quality])[1].tobytes()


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
        return cv2.cvtColor(np.asarray(self.sct.grab(mon)), cv2.COLOR_BGRA2BGR)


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
        lines += [f"Browser: {browser}", f"Active browser tab: {tab or '(new tab)'}"]
    else:
        lines.append(f"Focused window: {title or '(none)'}")
    return "\n".join(lines)


def ask_jev(cfg, api_key, screen_jpg, cam_jpg, app, title):
    b64 = lambda b: base64.b64encode(b).decode()
    assets = {"screen": {"type": "image", "format": "jpeg", "data_base64": b64(screen_jpg)}}
    state = (f"A student is being monitored by a study tracker.\n"
             f"What they are supposed to be studying: {cfg['study_subjects']}.\n"
             f"{describe_window(app, title)}")
    # Images are referenced ONLY inside the question that needs them: a reference in `state`
    # (or in several questions) is billed again for each question. Measured: 4.3k tokens
    # this way vs 9.7k with refs in state and three separate webcam questions.
    questions = {"screen": {
        "type": "choice",
        "instructions": "Judging from the screenshot `screen` of the active monitor and the focused window above, what is the student doing on the computer right now?",
        "criteria": {
            "studying": "Study work: notes, textbooks, PDFs, lecture videos, course sites, documents/essays, coding or problem sets, flashcards, research, AI chats about study topics.",
            "distracted": "Not study: social media, entertainment video or streams, games, shopping, memes, unrelated news, chatting about non-study things, unrelated browsing.",
            "neutral": "Ambiguous or idle: desktop, file explorer, settings, lock screen, music player only, loading page.",
        },
    }}
    if cam_jpg:
        assets["cam"] = {"type": "image", "format": "jpeg", "data_base64": b64(cam_jpg)}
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
    body = json.dumps({"model": cfg["jev_model"], "state": state, "questions": questions, "assets": assets}).encode()
    req = urllib.request.Request(cfg["jev_url"], body, {
        "Authorization": "Bearer " + api_key,
        "Content-Type": "application/json",
        "TypeSafe-Danger-Zone-Images": "true",
    })
    with urllib.request.urlopen(req, timeout=30) as r:
        return json.loads(r.read().decode())


def decide(screen, cam):
    """Combine Jev answers into one label, by priority."""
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
class Store:
    def __init__(self, path=DB_PATH):
        Path(path).parent.mkdir(parents=True, exist_ok=True)
        self.lock = threading.Lock()
        self.conn = sqlite3.connect(str(path), check_same_thread=False)
        self.conn.execute("""CREATE TABLE IF NOT EXISTS ticks(
            ts REAL, dur REAL, label TEXT, screen TEXT, present REAL, phone REAL,
            looking REAL, app TEXT, title TEXT, sent INTEGER, reason TEXT, tokens INTEGER)""")
        self.conn.execute("CREATE INDEX IF NOT EXISTS ticks_ts ON ticks(ts)")
        self.conn.execute("CREATE TABLE IF NOT EXISTS settings(key TEXT PRIMARY KEY, value TEXT)")
        self.conn.commit()

    def add_tick(self, row, idle_phone_since=None):
        with self.lock:
            self.conn.execute("INSERT INTO ticks VALUES(?,?,?,?,?,?,?,?,?,?,?,?)", row)
            if idle_phone_since is not None:  # the whole idle stretch was phone time
                self.conn.execute(f"UPDATE ticks SET label='phone' WHERE ts>? AND ts<? AND label IN "
                                  f"({','.join('?' * len(IDLE_PHONE_FROM))})",
                                  (idle_phone_since, row[0], *IDLE_PHONE_FROM))
            self.conn.commit()

    def study_today(self):
        midnight = datetime.now().replace(hour=0, minute=0, second=0, microsecond=0).timestamp()
        with self.lock:
            return self.conn.execute("SELECT COALESCE(SUM(dur),0) FROM ticks WHERE ts>=? AND label='studying'",
                                     (midnight,)).fetchone()[0]

    def goal_secs(self):
        with self.lock:
            row = self.conn.execute("SELECT value FROM settings WHERE key='daily_goal_secs'").fetchone()
        return float(row[0]) if row else 3600.0

    def set_goal_secs(self, secs):
        secs = max(15 * 60, min(16 * 3600, float(secs)))
        with self.lock:
            self.conn.execute("INSERT OR REPLACE INTO settings VALUES('daily_goal_secs', ?)", (str(secs),))
            self.conn.commit()
        return secs

    def summary(self, day, cfg):
        """Everything the dashboard shows for one day (a datetime.date)."""
        d0 = datetime(day.year, day.month, day.day)
        t0, t1 = d0.timestamp(), (d0 + timedelta(days=1)).timestamp()
        w0 = (d0 - timedelta(days=6)).timestamp()
        with self.lock:
            rows = self.conn.execute("SELECT ts,dur,label,app,sent,tokens FROM ticks WHERE ts>=? AND ts<? ORDER BY ts",
                                     (t0, t1)).fetchall()
            per_day = dict(self.conn.execute(
                "SELECT date(ts,'unixepoch','localtime'), SUM(dur) FROM ticks "
                "WHERE ts>=? AND ts<? AND label='studying' GROUP BY 1", (w0, t1)).fetchall())
        gap = cfg["tick_seconds"] * 3
        totals = {l: 0.0 for l in LABELS}
        distract_apps, segs = {}, []
        calls = tokens = 0
        for ts, dur, label, app, sent, tok in rows:
            totals[label] = totals.get(label, 0) + dur
            calls += sent or 0
            tokens += tok or 0
            if label == "distracted":
                distract_apps[app or "unknown"] = distract_apps.get(app or "unknown", 0) + dur
            start = ts - dur
            if segs and segs[-1]["label"] == label and start - segs[-1]["end"] < gap:
                segs[-1]["end"] = ts
            else:
                segs.append({"label": label, "start": start, "end": ts})

        def episodes(label, min_secs):
            return [s for s in segs if s["label"] == label and s["end"] - s["start"] >= min_secs]

        week = []
        for i in range(6, -1, -1):
            d = d0 - timedelta(days=i)
            week.append({"day": d.date(), "secs": per_day.get(d.strftime("%Y-%m-%d"), 0)})
        return {
            "totals": totals, "segments": segs,
            "left_desk": episodes("away", cfg["left_desk_min_seconds"]),
            "looked_away": episodes("looking_away", cfg["looked_away_min_seconds"]),
            "phone_pickups": episodes("phone", cfg["phone_min_seconds"]),
            "top_distract": sorted(distract_apps.items(), key=lambda kv: -kv[1])[:5],
            "week": week, "goal_secs": self.goal_secs(),
            "calls": calls, "usd": tokens * cfg["usd_per_million_tokens"] / 1e6,
        }


# ---------------------------------------------------------------- tracker thread
class Tracker(threading.Thread):
    """Runs the capture loop in the background. The UI reads `status` and `frames`."""

    def __init__(self, store, cfg, api_key):
        super().__init__(daemon=True)
        self.store, self.cfg, self.api_key = store, cfg, api_key
        self.paused = False
        self._halt = threading.Event()
        self.frames = {"screen": None, "cam": None}  # last JPEGs sent to Jev, memory only
        self.status = {"last": None, "last_check": None, "error": None, "calls": 0,
                       "study_today": store.study_today()}

    def stop(self):
        self._halt.set()

    def run(self):
        cfg = self.cfg
        screen = Screen()
        cam = None
        last_sent = {"screen": None, "cam": None, "cursor": None, "title": None, "t": 0}
        last_answer = {"screen": "neutral", "cam": None, "present": None, "phone": None, "looking": None}
        last_tick = time.time()

        while not self._halt.is_set():
            t0 = time.time()
            tick = cfg["tick_seconds"]
            if self.paused or not self.api_key:
                if cam:
                    cam.release()
                    cam = None
                self.frames = {"screen": None, "cam": None}
                last_tick = t0
                self._halt.wait(1)
                continue
            try:
                if cfg["use_webcam"] and (cam is None or cam.index != cfg["webcam_index"]):
                    if cam:
                        cam.release()
                    cam = Webcam(cfg["webcam_index"])
                elif not cfg["use_webcam"] and cam:
                    cam.release()
                    cam = None

                app, title = foreground_window()
                cur = cursor_pos()
                scr = screen.grab()
                frame = cam.grab() if cam else None
                s_th = thumb(scr)
                c_th = thumb(frame) if frame is not None else None

                reasons = []
                if t0 - last_sent["t"] >= cfg["heartbeat_seconds"]:
                    reasons.append("heartbeat")
                if title != last_sent["title"]:
                    reasons.append("window")
                lc = last_sent["cursor"]
                if lc is None or abs(cur[0] - lc[0]) + abs(cur[1] - lc[1]) >= cfg["mouse_move_pixels"]:
                    reasons.append("mouse")
                sc = changed_fraction(s_th, last_sent["screen"])
                if sc >= cfg["screen_change_fraction"]:
                    reasons.append(f"screen {sc:.1%}")
                if c_th is not None:
                    cc = changed_fraction(c_th, last_sent["cam"])
                    if cc >= cfg["webcam_change_fraction"]:
                        reasons.append(f"webcam {cc:.1%}")

                # Without a webcam, long input idleness is the only "left the desk" signal.
                idle = input_idle_seconds()
                no_cam_away = frame is None and idle >= cfg["input_idle_away_seconds"]

                sent = tokens = 0
                if reasons and not no_cam_away:
                    s_jpg = to_jpeg(scr, cfg["screen_image_max_side"])
                    c_jpg = to_jpeg(frame, cfg["webcam_image_max_side"]) if frame is not None else None
                    res = ask_jev(cfg, self.api_key, s_jpg, c_jpg, app, title)
                    a = res.get("answers", {})
                    self.frames = {"screen": s_jpg, "cam": c_jpg}
                    usage = res.get("usage", {})
                    self.status["last_check"] = {"ts": t0, "answers": a, "reasons": reasons,
                                                 "tokens": usage.get("input_tokens", 0)}
                    cp = (a.get("cam") or {}).get("probabilities") or {}
                    last_answer = {
                        "screen": (a.get("screen") or {}).get("choice", "neutral"),
                        "cam": (a.get("cam") or {}).get("choice"),
                        "present": 1 - cp["away"] if cp else None,
                        "phone": cp.get("phone") if cp else None,
                        "looking": 1 - cp["looking_away"] if cp else None,
                    }
                    tokens = usage.get("input_tokens", 0) + usage.get("output_tokens", 0)
                    last_sent = {"screen": s_th, "cam": c_th, "cursor": cur, "title": title, "t": t0}
                    sent = 1
                    self.status["calls"] += 1

                label = "away" if no_cam_away else decide(last_answer["screen"], last_answer["cam"])
                app_l = app.lower()
                study_app = app_l in [x.lower() for x in cfg["always_study_apps"]]
                if label in ("studying", "distracted", "other"):
                    if study_app:
                        label = "studying"
                    elif app_l in [x.lower() for x in cfg["always_distracting_apps"]]:
                        label = "distracted"

                # At the desk (webcam sees you) but no keyboard/mouse input for a while: assume
                # the phone. Screen distractions (e.g. a video) and away keep their own label,
                # and apps listed in always_study_apps (e.g. a lecture player) are exempt.
                idle_phone = (frame is not None and not study_app and label in IDLE_PHONE_FROM
                              and idle >= cfg["idle_phone_seconds"])
                if idle_phone:
                    label = "phone"

                now = time.time()
                dur = min(now - last_tick, tick * 3)  # don't credit sleep/suspend gaps
                last_tick = now
                self.store.add_tick((now, dur, label, last_answer["screen"], last_answer["present"],
                                     last_answer["phone"], last_answer["looking"], app, title[:300],
                                     sent, ",".join(reasons) if sent else "", tokens),
                                    idle_phone_since=now - idle if idle_phone else None)
                self.status["study_today"] = self.store.study_today()
                self.status["last"] = {"ts": now, "label": label, "app": app, "title": title[:200],
                                       "idle_phone_secs": idle if idle_phone else 0,
                                       "webcam_ok": frame is not None}
                self.status["error"] = None
            except urllib.error.HTTPError as e:
                msg = e.read().decode(errors="replace")[:200]
                self.status["error"] = ("Jev rejected the API key. Check it in Settings." if e.code in (401, 403)
                                        else f"Jev error {e.code}: {msg}")
            except urllib.error.URLError as e:
                self.status["error"] = f"Can't reach Jev ({e.reason}). Retrying…"
            except Exception as e:  # keep running through transient failures
                self.status["error"] = f"{type(e).__name__}: {e}"
            self._halt.wait(max(0.2, tick - (time.time() - t0)))
        if cam:
            cam.release()
