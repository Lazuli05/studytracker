"""Study Tracker desktop app: native window + system tray around the tracking engine in core.py."""
import ctypes
import os
import sys
import tempfile
import time
import winreg
from datetime import date, datetime, timedelta

from PySide6.QtCore import QPointF, QRectF, QSize, Qt, QTimer, Signal, QUrl
from PySide6.QtGui import (QAction, QColor, QDesktopServices, QFont, QGuiApplication, QIcon, QPainter,
                           QPainterPath, QPen, QPixmap)
from PySide6.QtWidgets import (QAbstractButton, QApplication, QCheckBox, QComboBox, QDialog, QDialogButtonBox, QFormLayout,
                               QFrame, QGridLayout, QHBoxLayout, QLabel, QLineEdit, QMainWindow, QMenu,
                               QMessageBox, QPlainTextEdit, QPushButton, QSizePolicy, QSpinBox,
                               QSystemTrayIcon, QToolTip, QVBoxLayout, QWidget)

import core
from core import LABELS, NAMES

# ---------------------------------------------------------------- theme
# Categorical slots in a fixed, colour-blind-checked order; each mode has its own steps.
LIGHT = dict(bg="#f5f5f3", surface="#ffffff", border="#e6e5e1", track="#efeeea", text="#111110",
             text2="#55544f", muted="#8b8a84", good="#1a7f37", err="#c0362c",
             studying="#2a78d6", distracted="#eb6834", phone="#1baf7a", away="#eda100",
             looking_away="#e87ba4", other="#c4c3bd")
DARK = dict(bg="#111110", surface="#1a1a19", border="#2a2a28", track="#262624", text="#f0efec",
            text2="#c3c2b7", muted="#8d8c85", good="#3fb950", err="#e66767",
            studying="#3987e5", distracted="#d95926", phone="#199e70", away="#c98500",
            looking_away="#d55181", other="#55544f")
T = dict(LIGHT)
DOTS = {"studying": "🟢", "distracted": "🔴", "phone": "🔴", "away": "🟠", "looking_away": "🟠",
        "other": "🟠", "paused": "⏸️"}

STYLE = """
QWidget { color: %(text)s; font-family: "Segoe UI Variable Text", "Segoe UI"; font-size: 10pt; }
QMainWindow, QDialog, #root { background: %(bg)s; }
#card { background: %(surface)s; border: 1px solid %(border)s; border-radius: 12px; }
#card QLabel { background: transparent; }
#cardTitle { color: %(text2)s; font-weight: 600; font-size: 9.5pt; }
#brand { font-size: 12pt; font-weight: 650; }
#eyebrow { color: %(text2)s; font-weight: 600; }
#big { font-family: "Segoe UI Variable Display", "Segoe UI"; font-size: 30pt; font-weight: 650; }
#kpiValue { font-family: "Segoe UI Variable Display", "Segoe UI"; font-size: 17pt; font-weight: 650; }
#sub, #foot { color: %(muted)s; font-size: 9pt; }
#err { color: %(err)s; font-size: 9pt; }
#verdict { font-size: 13pt; font-weight: 650; }
QPushButton { background: %(surface)s; border: 1px solid %(border)s; border-radius: 8px; padding: 5px 12px; }
QPushButton:hover { border-color: %(muted)s; }
QPushButton:disabled { color: %(muted)s; }
QPushButton#nav { border: none; background: transparent; font-size: 15pt; padding: 0 8px 2px 8px; color: %(text2)s; }
QPushButton#nav:disabled { color: %(border)s; }
QPushButton#link { border: none; background: transparent; padding: 0; color: %(muted)s; font-size: 9pt; text-align: left; }
QPushButton#link:hover { color: %(text)s; }
QPushButton#primary { background: %(studying)s; border-color: %(studying)s; color: white; }
#pill, #datenav { background: %(surface)s; border: 1px solid %(border)s; border-radius: 15px; }
#datenav { border-radius: 8px; }
#dayLabel { font-weight: 600; min-width: 110px; }
QLineEdit, QPlainTextEdit, QSpinBox, QComboBox { background: %(surface)s; border: 1px solid %(border)s;
    border-radius: 6px; padding: 4px 6px; selection-background-color: %(studying)s; }
QCheckBox::indicator { width: 14px; height: 14px; border: 1.5px solid %(muted)s; border-radius: 4px; background: %(surface)s; }
QCheckBox::indicator:checked { background: %(studying)s; border-color: %(studying)s; image: url(%(check)s); }
QToolTip { background: %(surface)s; color: %(text)s; border: 1px solid %(border)s; padding: 6px; }
QMenu { background: %(surface)s; border: 1px solid %(border)s; padding: 4px; }
QMenu::item { padding: 6px 18px; border-radius: 4px; }
QMenu::item:selected { background: %(track)s; }
"""


def is_dark():
    return QGuiApplication.styleHints().colorScheme() == Qt.ColorScheme.Dark


def check_mark_path():
    path = os.path.join(tempfile.gettempdir(), "studytracker-check.png")
    if not os.path.exists(path):
        pm = QPixmap(28, 28)
        pm.fill(Qt.transparent)
        p = QPainter(pm)
        p.setRenderHint(QPainter.Antialiasing)
        p.setPen(QPen(QColor("white"), 3.4, Qt.SolidLine, Qt.RoundCap, Qt.RoundJoin))
        p.drawPolyline([QPointF(7, 14.5), QPointF(12, 19.5), QPointF(21, 9)])
        p.end()
        pm.save(path)
    return path.replace("\\", "/")


def apply_theme(app):
    T.clear()
    T.update(DARK if is_dark() else LIGHT)
    app.setStyleSheet(STYLE % dict(T, check=check_mark_path()))


def fmt_dur(s):
    s = int(round(s or 0))
    h, m = divmod(s // 60, 60)
    return f"{h}h {m:02d}m" if h else f"{m}m" if m else f"{s}s" if s else "0m"


def fmt_time(ts):
    return datetime.fromtimestamp(ts).strftime("%H:%M")


def app_name(exe):
    n = (exe or "unknown").removesuffix(".exe").removesuffix(".EXE")
    return n[:1].upper() + n[1:]


def swatch(label, size=10):
    return f'<span style="color:{T[label]}; font-size:{size}pt">■</span>'


def tip_row(label, value):
    return f"{swatch(label)}&nbsp; {NAMES[label]} &nbsp;&nbsp;<b>{value}</b>"


# ---------------------------------------------------------------- small building blocks
class Card(QFrame):
    def __init__(self, title=None):
        super().__init__()
        self.setObjectName("card")
        self.body = QVBoxLayout(self)
        self.body.setContentsMargins(18, 16, 18, 16)
        self.body.setSpacing(10)
        if title:
            t = QLabel(title)
            t.setObjectName("cardTitle")
            self.body.addWidget(t)


def label(text="", name=None, wrap=False):
    w = QLabel(text)
    if name:
        w.setObjectName(name)
    w.setWordWrap(wrap)
    w.setTextFormat(Qt.RichText)
    return w


class Painted(QWidget):
    """Base for custom-drawn charts: hover tooltips over hit rectangles."""

    def __init__(self, height):
        super().__init__()
        self.setFixedHeight(height)
        self.setMouseTracking(True)
        self.hits = []  # (QRectF, tooltip html)

    def mouseMoveEvent(self, e):
        pos = e.position()
        for rect, tip in self.hits:
            if rect.contains(pos):
                QToolTip.showText(e.globalPosition().toPoint(), tip, self)
                return
        QToolTip.hideText()

    def painter(self):
        p = QPainter(self)
        p.setRenderHint(QPainter.Antialiasing)
        return p


def clip_round(p, rect, r):
    path = QPainterPath()
    path.addRoundedRect(rect, r, r)
    p.setClipPath(path)


class SplitBar(Painted):
    def __init__(self):
        super().__init__(28)
        self.totals = {}

    def set_data(self, totals):
        self.totals = totals
        self.update()

    def paintEvent(self, e):
        p = self.painter()
        r = QRectF(self.rect())
        clip_round(p, r, 6)
        p.fillRect(r, QColor(T["track"]))
        self.hits = []
        total = sum(self.totals.values())
        shown = [l for l in LABELS if self.totals.get(l, 0) > 0]
        if not total:
            return
        avail = r.width() - 2 * (len(shown) - 1)
        x = r.left()
        for l in shown:
            w = max(3.0, avail * self.totals[l] / total)
            seg = QRectF(x, r.top(), w, r.height())
            p.fillRect(seg, QColor(T[l]))
            self.hits.append((seg, tip_row(l, f"{100 * self.totals[l] / total:.1f}%") +
                              f"<br><span style='color:{T['muted']}'>{fmt_dur(self.totals[l])} of {fmt_dur(total)} tracked</span>"))
            x += w + 2


class GoalBar(Painted):
    def __init__(self):
        super().__init__(6)
        self.frac = 0.0

    def set_data(self, frac):
        self.frac = max(0.0, min(1.0, frac))
        self.update()

    def paintEvent(self, e):
        p = self.painter()
        r = QRectF(self.rect())
        clip_round(p, r, 3)
        p.fillRect(r, QColor(T["track"]))
        if self.frac > 0:
            fill = QRectF(r.left(), r.top(), r.width() * self.frac, r.height())
            path = QPainterPath()
            path.addRoundedRect(fill, 3, 3)
            p.fillPath(path, QColor(T["good"] if self.frac >= 1 else T["studying"]))


class Timeline(Painted):
    def __init__(self):
        super().__init__(62)
        self.segs = []
        self.empty_text = ""

    def set_data(self, segs, empty_text):
        self.segs, self.empty_text = segs, empty_text
        self.update()

    def paintEvent(self, e):
        p = self.painter()
        bar = QRectF(0, 0, self.width(), 36)
        p.save()
        clip_round(p, bar, 6)
        p.fillRect(bar, QColor(T["track"]))
        self.hits = []
        p.setPen(QColor(T["muted"]))
        f = p.font()
        f.setPointSizeF(8)
        p.setFont(f)
        if not self.segs:
            p.restore()
            p.setFont(f)
            p.setPen(QColor(T["muted"]))
            p.drawText(QRectF(0, 40, self.width(), 20), Qt.AlignLeft | Qt.AlignVCenter, self.empty_text)
            return
        a = int(self.segs[0]["start"] // 3600 * 3600)
        b = int(-(-self.segs[-1]["end"] // 3600) * 3600)
        b = max(b, a + 4 * 3600)
        span = b - a
        sx = lambda t: (t - a) / span * self.width()
        for s in self.segs:
            rect = QRectF(sx(s["start"]), 0, max(2.0, sx(s["end"]) - sx(s["start"])), 36)
            p.fillRect(rect, QColor(T[s["label"]]))
            self.hits.append((rect, tip_row(s["label"], fmt_dur(s["end"] - s["start"])) +
                              f"<br><span style='color:{T['muted']}'>{fmt_time(s['start'])} – {fmt_time(s['end'])}</span>"))
        p.restore()
        p.setFont(f)
        p.setPen(QColor(T["muted"]))
        hours = span // 3600
        step = 3 if hours > 12 else 2 if hours > 6 else 1
        for h in range(0, hours + 1, step):
            x = sx(a + h * 3600)
            align = Qt.AlignLeft if h == 0 else Qt.AlignRight if h == hours else Qt.AlignHCenter
            box = QRectF(x - (0 if h == 0 else 60 if h == hours else 30), 42, 60, 18)
            p.drawText(box, align | Qt.AlignVCenter, fmt_time(a + h * 3600))


class WeekChart(Painted):
    daySelected = Signal(object)

    def __init__(self):
        super().__init__(176)
        self.week, self.goal, self.selected = [], 3600, date.today()
        self.setCursor(Qt.PointingHandCursor)

    def set_data(self, week, goal, selected):
        self.week, self.goal, self.selected = week, goal, selected
        self.update()

    def paintEvent(self, e):
        p = self.painter()
        self.hits = []
        if not self.week:
            return
        top, bottom = 18, self.height() - 22
        H = bottom - top
        vmax = max(self.goal * 1.15, *(d["secs"] for d in self.week))
        n = len(self.week)
        colw = self.width() / n
        f = p.font()
        f.setPointSizeF(8)
        p.setFont(f)
        for i, d in enumerate(self.week):
            sel = d["day"] == self.selected
            bw = min(30.0, colw - 10)
            x = i * colw + (colw - bw) / 2
            h = max(2.0, H * d["secs"] / vmax)
            c = QColor(T["studying"])
            if not sel:
                c.setAlphaF(0.5)
            path = QPainterPath()
            path.addRoundedRect(QRectF(x, bottom - h, bw, h + 4), 4, 4)
            p.save()
            p.setClipRect(QRectF(x, top - 4, bw, bottom - top + 4))
            p.fillPath(path, c)
            p.restore()
            fb = QFont(f)
            fb.setBold(sel)
            p.setFont(fb)
            p.setPen(QColor(T["text"] if sel else T["muted"]))
            p.drawText(QRectF(i * colw, bottom + 4, colw, 18), Qt.AlignCenter, d["day"].strftime("%a"))
            p.setFont(f)
            self.hits.append((QRectF(i * colw, 0, colw, self.height()),
                              f"<b>{d['day'].strftime('%A, %b %d')}</b><br>{tip_row('studying', fmt_dur(d['secs']))}"))
        gy = bottom - H * self.goal / vmax
        pen = QPen(QColor(T["muted"]), 1, Qt.DashLine)
        p.setPen(pen)
        p.drawLine(QPointF(0, gy), QPointF(self.width(), gy))
        p.setPen(QColor(T["muted"]))
        tw = p.fontMetrics().horizontalAdvance("goal") + 6
        p.fillRect(QRectF(0, gy - 16, tw, 14), QColor(T["surface"]))
        p.drawText(QRectF(0, gy - 16, tw, 14), Qt.AlignLeft | Qt.AlignVCenter, "goal")

    def mousePressEvent(self, e):
        if self.week:
            i = int(e.position().x() // (self.width() / len(self.week)))
            if 0 <= i < len(self.week):
                self.daySelected.emit(self.week[i]["day"])


class BarList(Painted):
    """Rows of `name ... value` with a thin bar underneath (top distractions)."""

    def __init__(self):
        super().__init__(5 * 40)
        self.items, self.color, self.empty = [], "distracted", ""

    def set_data(self, items, color, empty):
        self.items, self.color, self.empty = items, color, empty
        self.update()

    def paintEvent(self, e):
        p = self.painter()
        if not self.items:
            p.setPen(QColor(T["muted"]))
            p.drawText(QRectF(0, 0, self.width(), 20), Qt.AlignLeft | Qt.AlignVCenter, self.empty)
            return
        vmax = self.items[0][1] or 1
        for i, (name, secs) in enumerate(self.items):
            y = i * 40
            p.setPen(QColor(T["text"]))
            p.drawText(QRectF(0, y, self.width() - 60, 20), Qt.AlignLeft | Qt.AlignVCenter,
                       p.fontMetrics().elidedText(name, Qt.ElideRight, int(self.width() - 70)))
            p.setPen(QColor(T["text2"]))
            p.drawText(QRectF(self.width() - 60, y, 60, 20), Qt.AlignRight | Qt.AlignVCenter, fmt_dur(secs))
            track = QRectF(0, y + 24, self.width(), 4)
            p.save()
            clip_round(p, track, 2)
            p.fillRect(track, QColor(T["track"]))
            p.fillRect(QRectF(0, y + 24, self.width() * secs / vmax, 4), QColor(T[self.color]))
            p.restore()


class Meters(Painted):
    """Jev's probabilities as small bars, grouped by question."""

    def __init__(self):
        super().__init__(0)
        self.groups = []

    def set_data(self, groups):
        self.groups = groups  # [(title, [(name, value, color, picked)])]
        rows = sum(1 + len(g[1]) for g in groups)
        self.setFixedHeight(rows * 20 + 4)
        self.update()

    def paintEvent(self, e):
        p = self.painter()
        y = 0
        f = p.font()
        f.setPointSizeF(8.5)
        for title, rows in self.groups:
            p.setFont(f)
            p.setPen(QColor(T["muted"]))
            p.drawText(QRectF(0, y, self.width(), 20), Qt.AlignLeft | Qt.AlignVCenter, title)
            y += 20
            for name, v, color, pick in rows:
                fb = QFont(f)
                fb.setBold(pick)
                p.setFont(fb)
                p.setPen(QColor(T["text"] if pick else T["text2"]))
                p.drawText(QRectF(0, y, 96, 20), Qt.AlignLeft | Qt.AlignVCenter, name)
                p.drawText(QRectF(self.width() - 40, y, 40, 20), Qt.AlignRight | Qt.AlignVCenter, f"{round(v * 100)}%")
                track = QRectF(100, y + 7, self.width() - 148, 6)
                p.save()
                clip_round(p, track, 3)
                p.fillRect(track, QColor(T["track"]))
                p.fillRect(QRectF(100, y + 7, (self.width() - 148) * v, 6), QColor(T[color]))
                p.restore()
                y += 20


class ImageBox(QWidget):
    def __init__(self, tag, placeholder):
        super().__init__()
        self.tag, self.placeholder, self.pix = tag, placeholder, None
        self.setMinimumHeight(120)
        self.setSizePolicy(QSizePolicy.Expanding, QSizePolicy.Fixed)
        self.setFixedHeight(128)

    def set_jpeg(self, data):
        if data:
            pm = QPixmap()
            pm.loadFromData(data, "JPG")
            self.pix = pm
        else:
            self.pix = None
        self.update()

    def paintEvent(self, e):
        p = QPainter(self)
        p.setRenderHints(QPainter.Antialiasing | QPainter.SmoothPixmapTransform)
        r = QRectF(self.rect())
        clip_round(p, r, 8)
        p.fillRect(r, QColor(T["track"]))
        if self.pix and not self.pix.isNull():
            scaled = self.pix.scaled(self.size() * self.devicePixelRatioF(), Qt.KeepAspectRatioByExpanding,
                                     Qt.SmoothTransformation)
            scaled.setDevicePixelRatio(self.devicePixelRatioF())
            sz = scaled.deviceIndependentSize()
            p.drawPixmap(QPointF((r.width() - sz.width()) / 2, (r.height() - sz.height()) / 2), scaled)
        else:
            p.setPen(QColor(T["muted"]))
            p.drawText(r, Qt.AlignCenter, self.placeholder)
        f = p.font()
        f.setPointSizeF(8)
        f.setBold(True)
        p.setFont(f)
        tw = p.fontMetrics().horizontalAdvance(self.tag) + 14
        pill = QRectF(6, r.height() - 26, tw, 20)
        path = QPainterPath()
        path.addRoundedRect(pill, 10, 10)
        p.fillPath(path, QColor(0, 0, 0, 160))
        p.setPen(QColor("white"))
        p.drawText(pill, Qt.AlignCenter, self.tag)


# ---------------------------------------------------------------- dialogs
class GoalDialog(QDialog):
    def __init__(self, parent, goal_secs):
        super().__init__(parent)
        self.setWindowTitle("Daily goal")
        lay = QHBoxLayout(self)
        self.h = QSpinBox()
        self.h.setRange(0, 16)
        self.h.setValue(int(goal_secs // 3600))
        self.m = QComboBox()
        self.m.addItems(["0", "15", "30", "45"])
        self.m.setCurrentText(str(int(goal_secs % 3600 // 60 // 15 * 15)))
        lay.addWidget(QLabel("Study goal per day:"))
        lay.addWidget(self.h)
        lay.addWidget(QLabel("h"))
        lay.addWidget(self.m)
        lay.addWidget(QLabel("m"))
        btns = QDialogButtonBox(QDialogButtonBox.Save | QDialogButtonBox.Cancel)
        btns.accepted.connect(self.accept)
        btns.rejected.connect(self.reject)
        lay.addWidget(btns)

    def secs(self):
        return self.h.value() * 3600 + int(self.m.currentText()) * 60


RUN_KEY = r"Software\Microsoft\Windows\CurrentVersion\Run"


def launch_command():
    if getattr(sys, "frozen", False):
        return f'"{sys.executable}" --minimized'
    pyw = os.path.join(os.path.dirname(sys.executable), "pythonw.exe")
    return f'"{pyw}" "{os.path.abspath(__file__)}" --minimized'


def autostart_enabled():
    try:
        with winreg.OpenKey(winreg.HKEY_CURRENT_USER, RUN_KEY) as k:
            winreg.QueryValueEx(k, "StudyTracker")
            return True
    except OSError:
        return False


def set_autostart(on):
    with winreg.OpenKey(winreg.HKEY_CURRENT_USER, RUN_KEY, 0, winreg.KEY_SET_VALUE) as k:
        if on:
            winreg.SetValueEx(k, "StudyTracker", 0, winreg.REG_SZ, launch_command())
        else:
            try:
                winreg.DeleteValue(k, "StudyTracker")
            except OSError:
                pass


class SettingsDialog(QDialog):
    def __init__(self, parent, cfg, api_key, first_run=False):
        super().__init__(parent)
        self.setWindowTitle("Study Tracker settings")
        self.setMinimumWidth(520)
        outer = QVBoxLayout(self)
        if first_run:
            intro = label("<b>Welcome!</b> Paste your Jev API key from TypeSafe AI to start tracking. "
                          "Everything else can stay as it is.", wrap=True)
            outer.addWidget(intro)
        form = QFormLayout()
        form.setLabelAlignment(Qt.AlignRight)
        form.setVerticalSpacing(10)
        outer.addLayout(form)

        key_row = QHBoxLayout()
        self.key = QLineEdit(api_key or "")
        self.key.setEchoMode(QLineEdit.Password)
        self.key.setPlaceholderText("apikey_…")
        show = QCheckBox("Show")
        show.toggled.connect(lambda on: self.key.setEchoMode(QLineEdit.Normal if on else QLineEdit.Password))
        key_row.addWidget(self.key)
        key_row.addWidget(show)
        form.addRow("Jev API key", key_row)
        get_key = label('<a href="https://typesafe.ai">Get a key from TypeSafe AI</a> · stored only on this PC', "sub")
        get_key.setOpenExternalLinks(True)
        form.addRow("", get_key)
        if first_run or not api_key:
            self.key.setFocus()

        cam_row = QHBoxLayout()
        self.webcam = QCheckBox("Use the webcam")
        self.webcam.setChecked(cfg["use_webcam"])
        self.cam_index = QSpinBox()
        self.cam_index.setRange(0, 9)
        self.cam_index.setValue(cfg["webcam_index"])
        self.cam_index.setPrefix("Camera ")
        cam_row.addWidget(self.webcam)
        cam_row.addSpacing(12)
        cam_row.addWidget(self.cam_index)
        cam_row.addStretch()
        form.addRow("Webcam", cam_row)

        self.subjects = QPlainTextEdit(cfg["study_subjects"])
        self.subjects.setFixedHeight(64)
        form.addRow("What you study", self.subjects)

        self.idle = QSpinBox()
        self.idle.setRange(1, 60)
        self.idle.setSuffix(" min")
        self.idle.setValue(max(1, round(cfg["idle_phone_seconds"] / 60)))
        form.addRow("At desk, no input for", self.idle)
        form.addRow("", label("…counts as phone time (needs the webcam).", "sub"))

        self.study_apps = QLineEdit(", ".join(cfg["always_study_apps"]))
        self.study_apps.setPlaceholderText("e.g. Anki.exe, SumatraPDF.exe")
        form.addRow("Always studying in", self.study_apps)
        self.distract_apps = QLineEdit(", ".join(cfg["always_distracting_apps"]))
        self.distract_apps.setPlaceholderText("e.g. Discord.exe, Steam.exe")
        form.addRow("Always distracted in", self.distract_apps)

        self.autostart = QCheckBox("Start Study Tracker when I sign in to Windows")
        self.autostart.setChecked(autostart_enabled())
        form.addRow("", self.autostart)

        bottom = QHBoxLayout()
        folder = QPushButton("Open data folder")
        folder.clicked.connect(lambda: QDesktopServices.openUrl(QUrl.fromLocalFile(str(core.APP_DIR))))
        bottom.addWidget(folder)
        bottom.addStretch()
        btns = QDialogButtonBox(QDialogButtonBox.Save | QDialogButtonBox.Cancel)
        btns.button(QDialogButtonBox.Save).setObjectName("primary")
        btns.accepted.connect(self.accept)
        btns.rejected.connect(self.reject)
        bottom.addWidget(btns)
        outer.addSpacing(6)
        outer.addLayout(bottom)

    def values(self):
        apps = lambda s: [a.strip() for a in s.split(",") if a.strip()]
        return {
            "api_key": self.key.text().strip(),
            "use_webcam": self.webcam.isChecked(),
            "webcam_index": self.cam_index.value(),
            "study_subjects": self.subjects.toPlainText().strip() or core.DEFAULTS["study_subjects"],
            "idle_phone_seconds": self.idle.value() * 60,
            "always_study_apps": apps(self.study_apps.text()),
            "always_distracting_apps": apps(self.distract_apps.text()),
            "autostart": self.autostart.isChecked(),
        }


# ---------------------------------------------------------------- main window
class Switch(QAbstractButton):
    """A small on/off switch with its label on the left."""
    def __init__(self, text):
        super().__init__()
        self.setCheckable(True)
        self.setText(text)
        self.setCursor(Qt.PointingHandCursor)

    def sizeHint(self):
        return QSize(self.fontMetrics().horizontalAdvance(self.text()) + 54, 30)

    def paintEvent(self, e):
        p = QPainter(self)
        p.setRenderHint(QPainter.Antialiasing)
        fm = self.fontMetrics()
        tw = fm.horizontalAdvance(self.text())
        p.setPen(QColor(T["text"] if self.isEnabled() else T["muted"]))
        p.drawText(QRectF(0, 0, tw + 2, self.height()), Qt.AlignVCenter | Qt.AlignLeft, self.text())
        track = QRectF(tw + 10, (self.height() - 20) / 2, 36, 20)
        on = self.isChecked()
        p.setPen(Qt.NoPen if on else QPen(QColor(T["muted"]), 1.2))
        p.setBrush(QColor(T["studying"]) if on else QColor(T["surface"]))
        p.drawRoundedRect(track, 10, 10)
        r = 7 if on else 6
        cx = track.right() - 10 if on else track.left() + 10
        p.setPen(Qt.NoPen)
        p.setBrush(QColor("white") if on else QColor(T["muted"]))
        p.drawEllipse(QPointF(cx, track.center().y()), r, r)


def dot_icon(color, size=64):
    pm = QPixmap(size, size)
    pm.fill(Qt.transparent)
    p = QPainter(pm)
    p.setRenderHint(QPainter.Antialiasing)
    p.setBrush(QColor(color))
    p.setPen(QPen(QColor("white"), size * 0.08))
    m = size * 0.1
    p.drawEllipse(QRectF(m, m, size - 2 * m, size - 2 * m))
    p.end()
    return QIcon(pm)


def app_icon():
    pm = QPixmap(256, 256)
    pm.fill(Qt.transparent)
    p = QPainter(pm)
    p.setRenderHint(QPainter.Antialiasing)
    path = QPainterPath()
    path.addRoundedRect(QRectF(8, 8, 240, 240), 56, 56)
    p.fillPath(path, QColor("#2a78d6"))
    p.setPen(QPen(QColor("white"), 22, Qt.SolidLine, Qt.RoundCap))
    p.setBrush(Qt.NoBrush)
    p.drawArc(QRectF(52, 52, 152, 152), 90 * 16, -280 * 16)
    p.drawLine(QPointF(128, 128), QPointF(128, 82))
    p.drawLine(QPointF(128, 128), QPointF(160, 146))
    p.end()
    return QIcon(pm)


class MainWindow(QMainWindow):
    def __init__(self, store, cfg, tracker):
        super().__init__()
        self.store, self.cfg, self.tracker = store, cfg, tracker
        self.day = date.today()
        self.follow_today = True
        self.shown_check = None
        self.quitting = False
        self.told_about_tray = False
        self.summary = None
        self.setWindowTitle(core.APP_NAME)
        self.setWindowIcon(app_icon())
        self.setMinimumSize(1060, 760)
        self.resize(1180, 800)

        root = QWidget()
        root.setObjectName("root")
        self.setCentralWidget(root)
        page = QVBoxLayout(root)
        page.setContentsMargins(20, 16, 20, 12)
        page.setSpacing(12)

        # header
        head = QHBoxLayout()
        brand = label("Study Tracker", "brand")
        head.addWidget(brand)
        head.addStretch()
        pill = QFrame()
        pill.setObjectName("pill")
        pl = QHBoxLayout(pill)
        pl.setContentsMargins(12, 4, 14, 4)
        self.pill_dot = label()
        self.pill_text = label("Starting…")
        self.pill_text.setStyleSheet("font-weight:600")
        pl.addWidget(self.pill_dot)
        pl.addWidget(self.pill_text)
        head.addWidget(pill)
        nav = QFrame()
        nav.setObjectName("datenav")
        nl = QHBoxLayout(nav)
        nl.setContentsMargins(2, 0, 2, 0)
        self.prev_btn = QPushButton("‹")
        self.next_btn = QPushButton("›")
        for b in (self.prev_btn, self.next_btn):
            b.setObjectName("nav")
            b.setCursor(Qt.PointingHandCursor)
        self.day_label = label("Today", "dayLabel")
        self.day_label.setAlignment(Qt.AlignCenter)
        nl.addWidget(self.prev_btn)
        nl.addWidget(self.day_label)
        nl.addWidget(self.next_btn)
        head.addWidget(nav)
        self.cam_switch = Switch("Webcam")
        self.cam_switch.setChecked(bool(self.cfg["use_webcam"]))
        self.cam_switch.setToolTip("Use the webcam to spot phone use and breaks. Off = screen only.")
        self.cam_switch.toggled.connect(self.set_webcam)
        head.addSpacing(6)
        head.addWidget(self.cam_switch)
        head.addSpacing(6)
        self.pause_btn = QPushButton("Pause")
        self.settings_btn = QPushButton("Settings")
        head.addWidget(self.pause_btn)
        head.addWidget(self.settings_btn)
        page.addLayout(head)
        self.prev_btn.clicked.connect(lambda: self.set_day(self.day - timedelta(days=1)))
        self.next_btn.clicked.connect(lambda: self.set_day(self.day + timedelta(days=1)))
        self.pause_btn.clicked.connect(self.toggle_pause)
        self.settings_btn.clicked.connect(self.open_settings)

        # tier 1: headline + KPIs
        row1 = QHBoxLayout()
        row1.setSpacing(12)
        hero = Card()
        hl = QHBoxLayout()
        hl.setSpacing(28)
        hero.body.addLayout(hl)
        left = QVBoxLayout()
        left.setSpacing(4)
        self.studied_label = label("Studied today", "eyebrow")
        self.studied = label("0m", "big")
        self.goal_bar = GoalBar()
        goal_row = QHBoxLayout()
        self.goal_btn = QPushButton("")
        self.goal_btn.setObjectName("link")
        self.goal_btn.setCursor(Qt.PointingHandCursor)
        self.goal_btn.setToolTip("Change your daily goal")
        self.goal_btn.clicked.connect(self.edit_goal)
        self.focus = label("", "sub")
        goal_row.addWidget(self.goal_btn)
        goal_row.addStretch()
        goal_row.addWidget(self.focus)
        left.addStretch()
        left.addWidget(self.studied_label)
        left.addWidget(self.studied)
        left.addSpacing(6)
        left.addWidget(self.goal_bar)
        left.addLayout(goal_row)
        left.addStretch()
        hl.addLayout(left, 10)
        right = QVBoxLayout()
        right.setSpacing(12)
        self.split = SplitBar()
        right.addStretch()
        right.addWidget(self.split)
        self.key = QGridLayout()
        self.key.setHorizontalSpacing(18)
        self.key.setVerticalSpacing(4)
        self.key_labels = {}
        for i, l in enumerate(LABELS):
            name, pct = label(), label()
            pct.setAlignment(Qt.AlignRight | Qt.AlignVCenter)
            self.key.addWidget(name, i // 2, (i % 2) * 2)
            self.key.addWidget(pct, i // 2, (i % 2) * 2 + 1)
            self.key_labels[l] = (name, pct)
        right.addLayout(self.key)
        right.addStretch()
        hl.addLayout(right, 14)
        row1.addWidget(hero, 15)
        kpis = QGridLayout()
        kpis.setSpacing(12)
        self.kpi = {}
        for i, key in enumerate(["distracted", "phone", "away", "looking_away"]):
            c = Card()
            c.body.setSpacing(2)
            c.body.setContentsMargins(16, 14, 16, 14)
            name, value, sub = label(), label("", "kpiValue"), label("", "sub")
            name.setStyleSheet("font-weight:600")
            for w in (name, value, sub):
                c.body.addWidget(w)
            kpis.addWidget(c, i // 2, i % 2)
            self.kpi[key] = (name, value, sub)
        row1.addLayout(kpis, 10)
        page.addLayout(row1)

        # tier 2: timeline
        tl = Card("Through the day")
        self.timeline = Timeline()
        tl.body.addWidget(self.timeline)
        page.addWidget(tl)

        # tier 3: detail
        row3 = QHBoxLayout()
        row3.setSpacing(12)
        dc = Card("Top distractions")
        self.distractions = BarList()
        dc.body.addWidget(self.distractions)
        dc.body.addStretch()
        wc = Card("Last 7 days")
        self.week = WeekChart()
        self.week.daySelected.connect(self.set_day)
        wc.body.addWidget(self.week)
        wc.body.addStretch()
        lc = Card("Live view")
        vr = QHBoxLayout()
        self.verdict_dot = label()
        self.verdict = label("—", "verdict")
        vr.addWidget(self.verdict_dot)
        vr.addWidget(self.verdict)
        vr.addStretch()
        lc.body.addLayout(vr)
        self.where = label("", "sub")
        self.where.setTextFormat(Qt.PlainText)
        self.where.setSizePolicy(QSizePolicy.Ignored, QSizePolicy.Preferred)
        lc.body.addWidget(self.where)
        self.shots = QWidget()
        shots = QHBoxLayout(self.shots)
        shots.setContentsMargins(0, 0, 0, 0)
        shots.setSpacing(8)
        self.img_screen = ImageBox("Screen", "No screenshot yet")
        self.img_cam = ImageBox("Webcam", "No webcam")
        shots.addWidget(self.img_screen, 16)
        shots.addWidget(self.img_cam, 10)
        lc.body.addWidget(self.shots)
        self.why_btn = QPushButton("▸  How Jev classified it")
        self.why_btn.setObjectName("link")
        self.why_btn.setCursor(Qt.PointingHandCursor)
        self.why_btn.clicked.connect(self.toggle_why)
        lc.body.addWidget(self.why_btn)
        self.meters = Meters()
        self.meters.hide()
        lc.body.addWidget(self.meters)
        self.key_btn = QPushButton("Add API key…")
        self.key_btn.setObjectName("primary")
        self.key_btn.setCursor(Qt.PointingHandCursor)
        self.key_btn.clicked.connect(lambda: self.open_settings(first_run=not self.tracker.api_key))
        self.key_btn.hide()
        lc.body.addWidget(self.key_btn, 0, Qt.AlignLeft)
        self.err = label("", "err", wrap=True)
        self.err.setTextFormat(Qt.PlainText)
        lc.body.addWidget(self.err)
        lc.body.addStretch()
        row3.addWidget(dc, 1)
        row3.addWidget(wc, 1)
        row3.addWidget(lc, 1)
        page.addLayout(row3, 1)

        foot = QHBoxLayout()
        self.foot = label("", "foot")
        foot.addWidget(self.foot)
        foot.addStretch()
        foot.addWidget(label("Images are sent to Jev only when something changes, and are never saved.", "foot"))
        page.addLayout(foot)

        # tray
        self.tray = QSystemTrayIcon(dot_icon(T["muted"]), self)
        menu = QMenu()
        self.act_open = QAction("Open Study Tracker", self, triggered=self.show_window)
        self.act_pause = QAction("Pause tracking", self, triggered=self.toggle_pause)
        self.act_cam = QAction("Use webcam", self, checkable=True)
        self.act_cam.setChecked(bool(self.cfg["use_webcam"]))
        self.act_cam.toggled.connect(self.set_webcam)
        act_settings = QAction("Settings…", self, triggered=self.open_settings)
        act_quit = QAction("Quit", self, triggered=self.quit)
        for a in (self.act_open, self.act_pause, self.act_cam, act_settings):
            menu.addAction(a)
        menu.addSeparator()
        menu.addAction(act_quit)
        self.tray.setContextMenu(menu)
        self.tray.activated.connect(lambda r: self.show_window() if r in (
            QSystemTrayIcon.Trigger, QSystemTrayIcon.DoubleClick) else None)
        self.tray.show()
        self._tray_state = None

        self.status_timer = QTimer(self, interval=1000, timeout=self.tick)
        self.status_timer.start()
        self.summary_timer = QTimer(self, interval=10000, timeout=self.refresh_summary)
        self.summary_timer.start()
        QGuiApplication.styleHints().colorSchemeChanged.connect(self.on_theme)
        self.set_day(date.today())
        self.tick()

    # -------------------------------------------------- actions
    def on_theme(self, *_):
        apply_theme(QApplication.instance())
        self.shown_check = None
        self.refresh_summary()
        self.tick()

    def set_day(self, d):
        today = date.today()
        self.day = min(d, today)
        self.follow_today = self.day == today
        if self.day == today:
            text = "Today"
        elif self.day == today - timedelta(days=1):
            text = "Yesterday"
        else:
            text = self.day.strftime("%a, %b %d").replace(" 0", " ")
        self.day_label.setText(text)
        self.studied_label.setText("Studied today" if self.day == today else f"Studied · {text}")
        self.next_btn.setEnabled(self.day < today)
        self.refresh_summary()

    def toggle_pause(self):
        self.tracker.paused = not self.tracker.paused
        self.tick()

    def set_webcam(self, on):
        on = bool(on)
        for w in (self.cam_switch, self.act_cam):
            if w.isChecked() != on:
                w.blockSignals(True)
                w.setChecked(on)
                w.blockSignals(False)
        self.cam_switch.update()
        if self.cfg["use_webcam"] != on:
            self.cfg["use_webcam"] = on
            self.save_cfg()
        self.tick()

    def save_cfg(self):
        core.save_config({k: v for k, v in self.cfg.items() if v != core.DEFAULTS.get(k)})

    def toggle_why(self):
        """Jev's answer takes the images' place, so the card never needs more height."""
        on = not self.meters.isVisible()
        self.meters.setVisible(on)
        self.shots.setVisible(not on)
        self.why_btn.setText("◂  Back to the images" if on else "▸  How Jev classified it")

    def edit_goal(self):
        dlg = GoalDialog(self, self.store.goal_secs())
        if dlg.exec() == QDialog.Accepted:
            self.store.set_goal_secs(max(15 * 60, dlg.secs()))
            self.refresh_summary()

    def open_settings(self, first_run=False):
        self.show_window()
        dlg = SettingsDialog(self, self.cfg, self.tracker.api_key, first_run)
        if dlg.exec() != QDialog.Accepted:
            return
        v = dlg.values()
        if v["api_key"] and v["api_key"] != self.tracker.api_key:
            core.save_api_key(v["api_key"])
            self.tracker.api_key = v["api_key"]
            self.tracker.status["error"] = None
        try:
            if v["autostart"] != autostart_enabled():
                set_autostart(v["autostart"])
        except OSError as e:
            QMessageBox.warning(self, "Study Tracker", f"Couldn't change the startup setting: {e}")
        for k in ("webcam_index", "study_subjects", "idle_phone_seconds",
                  "always_study_apps", "always_distracting_apps"):
            self.cfg[k] = v[k]  # the tracker reads this same dict every tick
        self.save_cfg()
        self.set_webcam(v["use_webcam"])

    def show_window(self):
        self.show()
        self.setWindowState(self.windowState() & ~Qt.WindowMinimized)
        self.raise_()
        self.activateWindow()

    def quit(self):
        self.quitting = True
        self.tracker.stop()
        self.tray.hide()
        QApplication.instance().quit()

    def closeEvent(self, e):
        if self.quitting:
            return e.accept()
        e.ignore()
        self.hide()
        if not self.told_about_tray:
            self.told_about_tray = True
            self.tray.showMessage("Study Tracker is still tracking",
                                  "It keeps running in the tray. Right-click the dot to pause or quit.",
                                  dot_icon(T["studying"]), 4000)

    # -------------------------------------------------- data → widgets
    def refresh_summary(self):
        if self.follow_today and self.day != date.today():  # past midnight
            self.set_day(date.today())
            return
        s = self.store.summary(self.day, self.cfg)
        self.summary = s
        t = s["totals"]
        tracked = sum(t.values())
        self.studied.setText(fmt_dur(t["studying"]))
        goal = s["goal_secs"]
        self.goal_bar.set_data(t["studying"] / goal)
        self.goal_btn.setText((f"{fmt_dur(goal)} goal reached  ✎" if t["studying"] >= goal
                               else f"{fmt_dur(goal - t['studying'])} to your {fmt_dur(goal)} goal  ✎"))
        self.focus.setText(f"{round(100 * t['studying'] / tracked)}% focused" if tracked else "")
        self.split.set_data(t)
        for l, (name, pct) in self.key_labels.items():
            name.setText(f"{swatch(l)}&nbsp; <span style='color:{T['text2']}'>{NAMES[l]}</span>")
            pct.setText(f"<b>{round(100 * t[l] / tracked) if tracked else 0}%</b>")

        plural = lambda n, w: f"{n} {w}" + ("" if n == 1 else "s")
        top = s["top_distract"]
        cards = {
            "distracted": ("Distracted on screen", fmt_dur(t["distracted"]),
                           f"mostly {app_name(top[0][0])}" if top else "off-task apps and sites"),
            "phone": ("On phone", fmt_dur(t["phone"]), plural(len(s["phone_pickups"]), "pickup")),
            "away": ("Left the desk", plural(len(s["left_desk"]), "time"),
                     f"{fmt_dur(t['away'])} away · breaks ≥ {self.cfg['left_desk_min_seconds']}s"),
            "looking_away": ("Looked away", plural(len(s["looked_away"]), "time"),
                             f"{fmt_dur(t['looking_away'])} total · ≥ {self.cfg['looked_away_min_seconds'] // 60} min each"),
        }
        for k, (title, value, sub) in cards.items():
            n, v, sb = self.kpi[k]
            n.setText(f"{swatch(k)}&nbsp; {title}")
            v.setText(value)
            sb.setText(sub)

        today = self.day == date.today()
        self.timeline.set_data(s["segments"], "No data yet today" if today else "No data for this day")
        self.distractions.set_data([(app_name(a), secs) for a, secs in top], "distracted",
                                   "Nothing distracting yet. Nice.")
        self.week.set_data(s["week"], goal, self.day)
        self.foot.setText(f"{s['calls']} Jev checks · ≈ ${s['usd']:.3f} spent {'today' if today else 'this day'}")

    def live_state(self):
        st = self.tracker.status
        if not self.tracker.api_key:
            return "nokey"
        if self.tracker.paused:
            return "paused"
        last = st["last"]
        if last and time.time() - last["ts"] < 20:
            return last["label"]
        return None

    def tick(self):
        st = self.tracker.status
        state = self.live_state()
        last = st["last"]
        name = {"nokey": "Add your API key", "paused": "Paused", None: "Starting…"}.get(state) or NAMES[state]
        color = T[state] if state in LABELS else T["muted"]
        self.pill_dot.setText(f'<span style="color:{color}; font-size:11pt">●</span>')
        self.pill_text.setText(name)
        self.verdict_dot.setText(f'<span style="color:{color}; font-size:13pt">●</span>')
        self.verdict.setText(name)
        self.pause_btn.setText("Resume" if self.tracker.paused else "Pause")
        self.pause_btn.setEnabled(bool(self.tracker.api_key))
        self.act_pause.setText("Resume tracking" if self.tracker.paused else "Pause tracking")

        if state == "nokey":
            self.set_where("Paste your Jev API key to start tracking.")
        elif last and state in LABELS:
            if last["idle_phone_secs"] and state == "phone":
                self.set_where(f"No keyboard or mouse for {fmt_dur(last['idle_phone_secs'])} at the desk, counted as phone")
            else:
                self.set_where(f"{app_name(last['app'])} · {last['title']}")
        else:
            self.set_where("")
        self.where.setToolTip(last["title"] if last else "")
        self.err.setText(st["error"] or "")
        self.key_btn.setVisible(state == "nokey" or "API key" in (st["error"] or ""))
        self.img_cam.setVisible(bool(self.cfg["use_webcam"]))

        check = st["last_check"]
        key = None if (self.tracker.paused or not check) else check["ts"]
        if key != self.shown_check:
            self.shown_check = key
            frames = self.tracker.frames if key else {"screen": None, "cam": None}
            self.img_screen.set_jpeg(frames["screen"])
            self.img_cam.set_jpeg(frames["cam"])
            self.update_meters(check if key else None)

        # live study clock: counts up between samples; the next sample adds the same time
        secs = st["study_today"]
        if state == "studying" and last:
            secs += max(0.0, min(time.time() - last["ts"], 5.0))
        secs = int(secs)
        clock = f"{secs // 3600}:{secs % 3600 // 60:02d}"
        dot = DOTS.get(state, "⚪")
        self.setWindowTitle(f"{dot} {clock} — Study Tracker")
        self.tray.setToolTip(f"Study Tracker — {name}\nStudied today: {fmt_dur(secs)}")
        if self._tray_state != (state, is_dark()):
            self._tray_state = (state, is_dark())
            self.tray.setIcon(dot_icon(color))

    def set_where(self, text):
        self.where_text = text
        self.where.setText(self.where.fontMetrics().elidedText(text, Qt.ElideRight, max(40, self.where.width())))

    def resizeEvent(self, e):
        super().resizeEvent(e)
        if hasattr(self, "where_text"):
            QTimer.singleShot(0, lambda: self.set_where(self.where_text))

    def update_meters(self, check):
        if not check:
            self.meters.set_data([])
            return
        a = check["answers"]
        sc = a.get("screen") or {}
        sp = sc.get("probabilities") or {}
        groups = [("Screen", [("Studying", sp.get("studying", 0), "studying", sc.get("choice") == "studying"),
                              ("Distracted", sp.get("distracted", 0), "distracted", sc.get("choice") == "distracted"),
                              ("Neutral", sp.get("neutral", 0), "other", sc.get("choice") == "neutral")])]
        cam = a.get("cam")
        if cam:
            cp = cam.get("probabilities") or {}
            groups.append(("Webcam", [(n, cp.get(k, 0), c, cam.get("choice") == k) for k, n, c in [
                ("attentive", "Attentive", "studying"), ("phone", "On phone", "phone"),
                ("looking_away", "Looking away", "looking_away"), ("away", "Away", "away")]]))
        when = datetime.fromtimestamp(check["ts"]).strftime("%H:%M:%S")
        groups.append((f"Checked {when} · triggered by {', '.join(check['reasons'])}", []))
        self.meters.set_data(groups)


# ---------------------------------------------------------------- entry point
def main():
    QApplication.setHighDpiScaleFactorRoundingPolicy(Qt.HighDpiScaleFactorRoundingPolicy.PassThrough)
    ctypes.windll.shell32.SetCurrentProcessExplicitAppUserModelID("StudyTracker.App")
    app = QApplication(sys.argv)
    app.setApplicationName(core.APP_NAME)
    app.setStyle("Fusion")
    app.setQuitOnLastWindowClosed(False)
    apply_theme(app)

    mutex = ctypes.windll.kernel32.CreateMutexW(None, False, "Local\\StudyTracker.SingleInstance")
    if ctypes.windll.kernel32.GetLastError() == 183:  # ERROR_ALREADY_EXISTS
        QMessageBox.information(None, core.APP_NAME,
                                "Study Tracker is already running.\nLook for its dot in the system tray.")
        return 0

    cfg = core.load_config()
    store = core.Store()
    tracker = core.Tracker(store, cfg, core.load_api_key())
    tracker.start()
    win = MainWindow(store, cfg, tracker)
    win.setWindowIcon(app_icon())
    app.setWindowIcon(app_icon())
    if "--snapshot" in sys.argv:  # dev aid: render the window off-screen to a PNG after a few samples, then quit
        out = sys.argv[sys.argv.index("--snapshot") + 1]
        win.setAttribute(Qt.WA_DontShowOnScreen)
        win.show()
        QTimer.singleShot(12000, lambda: (win.refresh_summary(), win.tick(), win.grab().save(out), win.quit()))
    elif "--minimized" not in sys.argv:
        win.show()
    if not tracker.api_key:
        QTimer.singleShot(300, lambda: win.open_settings(first_run=True))
    code = app.exec()
    tracker.stop()
    tracker.join(timeout=3)
    del mutex
    return code


if __name__ == "__main__":
    sys.exit(main())
