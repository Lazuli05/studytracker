"""Study Tracker desktop app: native window + system tray around the tracking engine in core.py."""
import ctypes
import os
import sys
import tempfile
import time
import winreg
from datetime import date, datetime, timedelta
from functools import lru_cache
from pathlib import Path

from PySide6.QtCore import QByteArray, QPointF, QRectF, QSize, Qt, QTimer, Signal, QUrl
from PySide6.QtGui import (QAction, QColor, QConicalGradient, QDesktopServices, QFont, QFontDatabase, QIcon,
                           QLinearGradient, QPainter, QPainterPath, QPalette, QPen, QPixmap, QRadialGradient)
from PySide6.QtSvg import QSvgRenderer
from PySide6.QtWidgets import (QApplication, QCheckBox, QComboBox, QDialog, QDialogButtonBox, QFormLayout,
                               QFrame, QHBoxLayout, QLabel, QLineEdit, QMainWindow, QMenu, QMessageBox,
                               QPlainTextEdit, QProxyStyle, QPushButton, QSizePolicy, QSpinBox, QSystemTrayIcon,
                               QToolTip, QVBoxLayout, QWidget)

import core
from core import LABELS, NAMES

ASSETS = Path(getattr(sys, "_MEIPASS", Path(__file__).resolve().parent)) / "assets"

# ---------------------------------------------------------------- theme
# Y2K liquid metal, borrowed from the MuQ DJ player: gunmetal body, chrome capsules, aqua glow.
T = dict(bg_top="#161b22", bg_bottom="#06080b", panel="#12161c", edge="#2c3440", edge_light="#5d6877",
         text="#e3eaf2", text2="#b4bfcc", muted="#8492a3", faint="#566273", track="#05070a",
         aqua="#4fd8ff", aqua_deep="#0a86c0", iris_a="#8a5cff", iris_b="#3fe0ff", err="#ff6b6b",
         studying="#4fd8ff", distracted="#ff8a4c", phone="#a77bff", away="#f2b33d",
         looking_away="#ff6fae", other="#5d6877")
DOTS = {"studying": "🟢", "distracted": "🔴", "phone": "🔴", "away": "🟠", "looking_away": "🟠",
        "other": "🟠", "paused": "⏸️"}
DISPLAY = "Michroma"
BODY = "Exo 2"

GLOSS = "qlineargradient(x1:0, y1:0, x2:0, y2:1, stop:0 {}, stop:0.48 {}, stop:0.52 {}, stop:1 {})"
CHROME = GLOSS.format("#4a5563", "#2a313b", "#1c222a", "#262d37")
CHROME_HOVER = GLOSS.format("#5a6676", "#333b47", "#222932", "#2e3642")
AQUA_GLOSS = GLOSS.format("#a6f0ff", "#33bdf0", "#0a86c0", "#29b8ee")
AQUA_HOVER = GLOSS.format("#c2f6ff", "#4fcaf5", "#1395d0", "#3cc4f3")
ROUND = "qradialgradient(cx:0.5, cy:0.2, radius:0.9, fx:0.5, fy:0.15, stop:0 #66727f, stop:0.5 #2c343e, stop:1 #161b22)"
ROUND_HOVER = "qradialgradient(cx:0.5, cy:0.2, radius:0.9, fx:0.5, fy:0.15, stop:0 #7a8795, stop:0.5 #343d48, stop:1 #1a2028)"

STYLE = """
* { outline: none; }
QWidget { color: %(text)s; background: transparent; font-family: "Exo 2", "Segoe UI"; font-size: 10pt;
    selection-background-color: %(aqua_deep)s; selection-color: white; }
#Root { background: qlineargradient(x1:0, y1:0, x2:0.3, y2:1, stop:0 %(bg_top)s, stop:1 %(bg_bottom)s); }
QDialog { background: qlineargradient(x1:0, y1:0, x2:0, y2:1, stop:0 #1c232c, stop:1 #0b0e12); }
QToolTip { background: #1b2129; color: %(text)s; border: 1px solid %(edge_light)s; padding: 6px 9px; border-radius: 8px; }

#Brand { font-family: "Michroma"; font-size: 13px; }
#Section { color: %(aqua)s; font-family: "Michroma"; font-size: 8px; }
#Crumb { color: %(text)s; font-family: "Michroma"; font-size: 10px; min-width: 150px; }
#Verdict { font-family: "Michroma"; font-size: 24px; }
#Where { color: %(aqua)s; font-size: 15px; font-weight: 600; }
#StatValue { font-family: "Michroma"; font-size: 19px; }
#StatLabel { color: %(muted)s; font-family: "Michroma"; font-size: 8px; }
#Legend { color: %(muted)s; font-family: "Michroma"; font-size: 8px; }
#Sub { color: %(muted)s; }
#Faint { color: %(faint)s; font-size: 9pt; }
#Err { color: %(err)s; }

#Console { background: qlineargradient(x1:0, y1:0, x2:0, y2:1, stop:0 rgba(70,80,96,120), stop:0.5 rgba(24,29,37,170),
    stop:1 rgba(12,15,19,210)); border: 1px solid rgba(255,255,255,26); border-top-color: rgba(255,255,255,80);
    border-radius: 36px; }

QPushButton { background: %(chrome)s; border: 1px solid #3a4350; border-top-color: #7a8696; border-radius: 15px;
    padding: 6px 16px; min-height: 18px; color: %(text)s; }
QPushButton:hover { background: %(chrome_hover)s; }
QPushButton:pressed { background: #1a1f26; }
QPushButton:disabled { color: %(faint)s; }
QPushButton#Pill { font-family: "Michroma"; font-size: 9px; padding: 8px 16px; }
QPushButton#Pill:checked, QPushButton#PillAqua { background: %(aqua_gloss)s; color: #03202c;
    border-color: #8fe9ff; border-top-color: #e6fbff; }
QPushButton#Pill:checked:hover, QPushButton#PillAqua:hover { background: %(aqua_hover)s; }
QPushButton#PillAqua { font-family: "Michroma"; font-size: 9px; padding: 8px 18px; }
QPushButton#Round { background: %(round)s; border: 1px solid #12161b; border-top-color: #8a96a6;
    border-radius: 28px; min-width: 56px; max-width: 56px; min-height: 56px; max-height: 56px; padding: 0; }
QPushButton#Round:hover { background: %(round_hover)s; }
QPushButton#RoundSmall { background: %(round)s; border: 1px solid #12161b; border-top-color: #8a96a6;
    border-radius: 19px; min-width: 38px; max-width: 38px; min-height: 38px; max-height: 38px; padding: 0; }
QPushButton#RoundSmall:hover { background: %(round_hover)s; }
QPushButton#Nav { background: transparent; border: none; color: %(muted)s; font-size: 17pt; padding: 0 10px 3px 10px; }
QPushButton#Nav:hover { color: %(aqua)s; }
QPushButton#Nav:disabled { color: %(edge)s; }
QPushButton#Link { background: transparent; border: none; padding: 0; min-height: 0; color: %(muted)s;
    font-size: 9pt; text-align: left; }
QPushButton#Link:hover { color: %(aqua)s; }

QLineEdit, QPlainTextEdit, QSpinBox, QComboBox { background: #07090c; border: 1px solid %(edge)s;
    border-bottom-color: #3d4756; border-radius: 12px; padding: 6px 12px; color: %(text)s; }
QLineEdit:focus, QPlainTextEdit:focus, QSpinBox:focus, QComboBox:focus { border-color: %(aqua)s; }
QSpinBox::up-button, QSpinBox::down-button { width: 0; border: none; }
QComboBox::drop-down { border: none; width: 18px; }
QComboBox QAbstractItemView { background: #12161c; border: 1px solid %(edge_light)s; selection-background-color: %(aqua_deep)s; }
QCheckBox { spacing: 8px; }
QCheckBox::indicator { width: 16px; height: 16px; border: 1px solid #3a4350; border-top-color: #7a8696;
    border-radius: 6px; background: %(chrome)s; }
QCheckBox::indicator:checked { background: %(aqua_gloss)s; border-color: #8fe9ff; image: url(%(check)s); }

QMenu { background: qlineargradient(x1:0, y1:0, x2:0, y2:1, stop:0 #232a34, stop:1 #14181e);
    border: 1px solid %(edge_light)s; border-top-color: #7a8696; border-radius: 14px; padding: 7px; }
QMenu::item { padding: 7px 28px 7px 12px; border-radius: 10px; background: transparent; }
QMenu::item:selected { background: %(aqua_gloss)s; color: #03202c; }
QMenu::indicator { width: 14px; height: 14px; left: 6px; }
QMenu::separator { height: 1px; background: %(edge)s; margin: 5px 8px; }
QScrollBar:vertical { background: transparent; width: 10px; margin: 3px; }
QScrollBar::handle:vertical { background: #3a434f; border-radius: 4px; min-height: 30px; }
QScrollBar::add-line, QScrollBar::sub-line, QScrollBar::add-page, QScrollBar::sub-page { background: none; border: none; height: 0; }
"""

ICONS = {
    "play": '<path d="M8.2 5.6v12.8c0 .9 1 1.4 1.7.9l9.4-6.4c.6-.4.6-1.4 0-1.8L9.9 4.7c-.7-.5-1.7 0-1.7.9z" fill="currentColor"/>',
    "pause": '<rect x="6.6" y="5.2" width="3.4" height="13.6" rx="1.7" fill="currentColor"/>'
             '<rect x="14" y="5.2" width="3.4" height="13.6" rx="1.7" fill="currentColor"/>',
    "cam": '<rect x="3.5" y="6.5" width="12.5" height="11" rx="3"/><path d="m16 10.5 4.5-2.6v8.2L16 13.5"/>',
    "tune": '<path d="M4.5 7.5h8.3M17.2 7.5h2.3M4.5 16.5h2.3M11.2 16.5h8.3"/><circle cx="15" cy="7.5" r="2.2"/>'
            '<circle cx="9" cy="16.5" r="2.2"/>',
}


def load_fonts():
    for f in (ASSETS / "fonts").glob("*.ttf"):
        QFontDatabase.addApplicationFont(str(f))


def display_font(px, spacing=1.0):
    f = QFont()
    f.setFamilies([DISPLAY, "Bahnschrift", "Segoe UI"])
    f.setPixelSize(px)
    f.setLetterSpacing(QFont.AbsoluteSpacing, spacing)
    f.setCapitalization(QFont.AllUppercase)
    return f


def body_font(px, weight=QFont.Normal):
    f = QFont()
    f.setFamilies([BODY, "Segoe UI"])
    f.setPixelSize(px)
    f.setWeight(weight)
    return f


@lru_cache(maxsize=64)
def icon_pixmap(name, color, size=20, ratio=2.0):
    svg = (f'<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="{color}" '
           f'stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round">{ICONS[name]}</svg>'
           ).replace("currentColor", color)
    pm = QPixmap(round(size * ratio), round(size * ratio))
    pm.fill(Qt.transparent)
    p = QPainter(pm)
    p.setRenderHints(QPainter.Antialiasing | QPainter.SmoothPixmapTransform)
    QSvgRenderer(QByteArray(svg.encode())).render(p)
    p.end()
    pm.setDevicePixelRatio(ratio)
    return pm


def icon(name, color=None, checked=None, size=20):
    ic = QIcon()
    ic.addPixmap(icon_pixmap(name, color or T["text"], size), QIcon.Normal, QIcon.Off)
    ic.addPixmap(icon_pixmap(name, checked or color or T["text"], size), QIcon.Normal, QIcon.On)
    return ic


def check_mark_path():
    path = os.path.join(tempfile.gettempdir(), "studytracker-check-y2k.png")
    if not os.path.exists(path):
        pm = QPixmap(32, 32)
        pm.fill(Qt.transparent)
        p = QPainter(pm)
        p.setRenderHint(QPainter.Antialiasing)
        p.setPen(QPen(QColor("#03202c"), 3.6, Qt.SolidLine, Qt.RoundCap, Qt.RoundJoin))
        p.drawPolyline([QPointF(8.5, 16.5), QPointF(13.5, 21.5), QPointF(23.5, 10.5)])
        p.end()
        pm.save(path)
    return path.replace("\\", "/")


class Y2KStyle(QProxyStyle):
    """Fusion, plus frameless translucent popups so menus get real rounded corners."""

    def __init__(self):
        super().__init__("Fusion")

    def polish(self, target):
        if isinstance(target, QMenu) and not target.testAttribute(Qt.WA_TranslucentBackground):
            target.setWindowFlags(target.windowFlags() | Qt.FramelessWindowHint | Qt.NoDropShadowWindowHint)
            target.setAttribute(Qt.WA_TranslucentBackground)
        return super().polish(target)


def apply_theme(app):
    load_fonts()
    app.setStyle(Y2KStyle())
    pal = QPalette()
    for role, c in [(QPalette.Window, T["panel"]), (QPalette.WindowText, T["text"]), (QPalette.Base, "#07090c"),
                    (QPalette.AlternateBase, "#0d1116"), (QPalette.Text, T["text"]), (QPalette.Button, "#1c222a"),
                    (QPalette.ButtonText, T["text"]), (QPalette.Highlight, T["aqua_deep"]),
                    (QPalette.HighlightedText, "#ffffff"), (QPalette.Link, T["aqua"]),
                    (QPalette.ToolTipBase, "#1b2129"), (QPalette.ToolTipText, T["text"]),
                    (QPalette.PlaceholderText, T["faint"])]:
        pal.setColor(role, QColor(c))
    app.setPalette(pal)
    app.setFont(body_font(13))
    app.setStyleSheet(STYLE % dict(T, chrome=CHROME, chrome_hover=CHROME_HOVER, aqua_gloss=AQUA_GLOSS,
                                   aqua_hover=AQUA_HOVER, round=ROUND, round_hover=ROUND_HOVER,
                                   check=check_mark_path()))


# ---------------------------------------------------------------- formatting
def fmt_dur(s):
    s = int(s)
    h, m = divmod(s // 60, 60)
    return f"{h}h {m:02d}m" if h else f"{m}m" if m else f"{s}s" if s else "0m"


def fmt_time(ts):
    return datetime.fromtimestamp(ts).strftime("%H:%M")


def app_name(exe):
    n = (exe or "unknown").removesuffix(".exe").removesuffix(".EXE")
    return n[:1].upper() + n[1:]


def dot(label_or_color, size=9):
    c = T.get(label_or_color, label_or_color)
    return f'<span style="color:{c}; font-size:{size}pt; font-family:Segoe UI">●</span>'


def num(text):
    return f"<span style='color:{T['text']}; font-family:\"Exo 2\"; font-size:9pt; font-weight:600'>{text}</span>"


def tip_row(label, value):
    return f"{dot(label)}&nbsp; {NAMES[label]} &nbsp;&nbsp;<b>{value}</b>"


def label(text="", name=None, wrap=False):
    w = QLabel(text)
    if name:
        w.setObjectName(name)
    w.setWordWrap(wrap)
    w.setTextFormat(Qt.RichText)
    return w


def section(text):
    return label(text.upper(), "Section")


def rounded(rect, r):
    path = QPainterPath()
    path.addRoundedRect(rect, r, r)
    return path


# ---------------------------------------------------------------- painted widgets
class Painted(QWidget):
    """Base for custom-drawn charts: hover tooltips over hit rectangles."""

    def __init__(self, height=None):
        super().__init__()
        if height:
            self.setFixedHeight(height)
        self.setMouseTracking(True)
        self.hits = []

    def mouseMoveEvent(self, e):
        pos = e.position()
        for rect, tip in self.hits:
            if rect.contains(pos):
                QToolTip.showText(e.globalPosition().toPoint(), tip, self)
                return
        QToolTip.hideText()

    def painter(self):
        p = QPainter(self)
        p.setRenderHints(QPainter.Antialiasing | QPainter.TextAntialiasing)
        return p


class Dial(QWidget):
    """Today's study time inside a glass disc, ringed by progress toward the daily goal."""
    clicked = Signal()

    def __init__(self):
        super().__init__()
        self.setMinimumSize(290, 290)
        self.setCursor(Qt.PointingHandCursor)
        self.setToolTip("Click to change your daily goal")
        self.studied, self.goal, self.focus, self.caption = 0, 3600, None, "STUDIED TODAY"

    def set_data(self, studied, goal, focus, caption):
        self.studied, self.goal, self.focus, self.caption = studied, goal, focus, caption
        self.update()

    def mouseReleaseEvent(self, e):
        if self.rect().contains(e.position().toPoint()):
            self.clicked.emit()

    def paintEvent(self, e):
        p = QPainter(self)
        p.setRenderHints(QPainter.Antialiasing | QPainter.TextAntialiasing)
        side = min(self.width(), self.height()) - 12
        c = QPointF(self.width() / 2, self.height() / 2)
        outer = QRectF(c.x() - side / 2, c.y() - side / 2, side, side)

        disc = outer.adjusted(16, 16, -16, -16)
        g = QLinearGradient(disc.topLeft(), disc.bottomRight())
        g.setColorAt(0, QColor(58, 72, 86, 170))
        g.setColorAt(0.55, QColor(22, 27, 34, 200))
        g.setColorAt(1, QColor(14, 38, 48, 190))
        p.setPen(QPen(QColor(255, 255, 255, 30), 1))
        p.setBrush(g)
        p.drawEllipse(disc)
        p.setPen(QPen(QColor(255, 255, 255, 14), 1))
        p.setBrush(Qt.NoBrush)
        p.drawEllipse(disc.adjusted(26, 26, -26, -26))

        ring = outer.adjusted(5, 5, -5, -5)
        p.setPen(QPen(QColor(T["track"]), 10, Qt.SolidLine, Qt.RoundCap))
        p.drawEllipse(ring)
        p.setPen(QPen(QColor(255, 255, 255, 22), 1))
        p.drawEllipse(ring.adjusted(-5.5, -5.5, 5.5, 5.5))
        frac = max(0.0, min(1.0, self.studied / self.goal)) if self.goal else 0
        if frac > 0:
            cg = QConicalGradient(c, 90)
            cg.setColorAt(0.0, QColor(T["aqua"]))
            cg.setColorAt(0.4, QColor(T["iris_a"]))
            cg.setColorAt(0.7, QColor(T["iris_b"]))
            cg.setColorAt(1.0, QColor(T["aqua"]))
            glow = QColor(T["aqua"])
            glow.setAlpha(45)
            p.setPen(QPen(glow, 20, Qt.SolidLine, Qt.RoundCap))
            p.drawArc(ring, 90 * 16, int(-frac * 360 * 16))
            p.setPen(QPen(cg, 10, Qt.SolidLine, Qt.RoundCap))
            p.drawArc(ring, 90 * 16, int(-frac * 360 * 16))

        p.setFont(display_font(8, 2))
        p.setPen(QColor(T["aqua"]))
        p.drawText(QRectF(outer.left(), c.y() - 56, side, 16), Qt.AlignCenter, self.caption)
        h, m = divmod(int(self.studied) // 60, 60)
        p.setFont(display_font(40, 0))
        p.setPen(QColor(T["text"]))
        p.drawText(QRectF(outer.left(), c.y() - 36, side, 52), Qt.AlignCenter, f"{h}:{m:02d}")
        p.setFont(display_font(8, 1.5))
        p.setPen(QColor(T["muted"]))
        goal_text = "GOAL REACHED" if frac >= 1 else f"OF {fmt_dur(self.goal)} GOAL  ✎"
        p.drawText(QRectF(outer.left(), c.y() + 20, side, 16), Qt.AlignCenter, goal_text)
        if self.focus is not None:
            p.setFont(body_font(12))
            p.setPen(QColor(T["faint"]))
            p.drawText(QRectF(outer.left(), c.y() + 40, side, 18), Qt.AlignCenter, f"{self.focus}% focused")


class Timeline(Painted):
    def __init__(self):
        super().__init__(50)
        self.segs, self.empty_text = [], ""

    def set_data(self, segs, empty_text):
        self.segs, self.empty_text = segs, empty_text
        self.update()

    def paintEvent(self, e):
        p = self.painter()
        bar = QRectF(0.5, 0.5, self.width() - 1, 24)
        path = rounded(bar, 12)
        p.fillPath(path, QColor(T["track"]))
        self.hits = []
        if not self.segs:
            p.setPen(QPen(QColor("#2a323d"), 1))
            p.drawPath(path)
            p.setFont(display_font(8))
            p.setPen(QColor(T["faint"]))
            p.drawText(bar, Qt.AlignCenter, self.empty_text)
            return
        a = int(self.segs[0]["start"] // 3600 * 3600)
        b = int(-(-self.segs[-1]["end"] // 3600) * 3600)
        b = max(b, a + 4 * 3600)
        span = b - a
        sx = lambda t: bar.left() + (t - a) / span * bar.width()
        p.save()
        p.setClipPath(path)
        for s in self.segs:
            rect = QRectF(sx(s["start"]), bar.top(), max(2.0, sx(s["end"]) - sx(s["start"])), bar.height())
            p.fillRect(rect, QColor(T[s["label"]]))
            self.hits.append((rect, tip_row(s["label"], fmt_dur(s["end"] - s["start"])) +
                              f"<br><span style='color:{T['muted']}'>{fmt_time(s['start'])} – {fmt_time(s['end'])}</span>"))
        gloss = QLinearGradient(0, bar.top(), 0, bar.bottom())
        gloss.setColorAt(0, QColor(255, 255, 255, 70))
        gloss.setColorAt(0.45, QColor(255, 255, 255, 18))
        gloss.setColorAt(0.55, QColor(0, 0, 0, 0))
        gloss.setColorAt(1, QColor(0, 0, 0, 60))
        p.fillRect(bar, gloss)
        p.restore()
        p.setPen(QPen(QColor(255, 255, 255, 30), 1))
        p.drawPath(path)
        p.setFont(display_font(8))
        p.setPen(QColor(T["faint"]))
        hours = span // 3600
        step = 3 if hours > 12 else 2 if hours > 6 else 1
        for h in range(0, hours + 1, step):
            x = sx(a + h * 3600)
            align = Qt.AlignLeft if h == 0 else Qt.AlignRight if h == hours else Qt.AlignHCenter
            box = QRectF(x - (0 if h == 0 else 70 if h == hours else 35), 32, 70, 16)
            p.drawText(box, align | Qt.AlignVCenter, fmt_time(a + h * 3600))


class WeekChart(Painted):
    daySelected = Signal(object)

    def __init__(self):
        super().__init__(130)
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
        top, bottom = 14, self.height() - 22
        H = bottom - top
        vmax = max(self.goal * 1.15, *(d["secs"] for d in self.week))
        colw = self.width() / len(self.week)
        for i, d in enumerate(self.week):
            sel = d["day"] == self.selected
            bw = min(22.0, colw - 14)
            x = i * colw + (colw - bw) / 2
            h = max(3.0, H * d["secs"] / vmax)
            r = QRectF(x, bottom - h, bw, h)
            g = QLinearGradient(0, r.top(), 0, r.bottom())
            hi, lo = QColor(T["aqua"]), QColor(T["aqua_deep"])
            if not sel:
                hi.setAlpha(80)
                lo.setAlpha(50)
            g.setColorAt(0, hi)
            g.setColorAt(1, lo)
            p.fillPath(rounded(r, min(6.0, bw / 2, h / 2)), g)
            p.setFont(display_font(7, 1))
            p.setPen(QColor(T["text"] if sel else T["faint"]))
            p.drawText(QRectF(i * colw, bottom + 6, colw, 14), Qt.AlignCenter, d["day"].strftime("%a"))
            self.hits.append((QRectF(i * colw, 0, colw, self.height()),
                              f"<b>{d['day'].strftime('%A, %b %d')}</b><br>{tip_row('studying', fmt_dur(d['secs']))}"))
        gy = bottom - H * self.goal / vmax
        p.setPen(QPen(QColor(T["edge_light"]), 1, Qt.DashLine))
        p.drawLine(QPointF(0, gy), QPointF(self.width(), gy))

    def mousePressEvent(self, e):
        if self.week:
            i = int(e.position().x() // (self.width() / len(self.week)))
            if 0 <= i < len(self.week):
                self.daySelected.emit(self.week[i]["day"])


class Meters(Painted):
    """Jev's probabilities as thin capsules, grouped by question."""

    def __init__(self):
        super().__init__()
        self.groups = []

    def set_data(self, groups):
        self.groups = groups
        rows = sum(1 + len(g[1]) for g in groups)
        self.setFixedHeight(rows * 22 + 4)
        self.update()

    def paintEvent(self, e):
        p = self.painter()
        y = 0
        for title, rows in self.groups:
            p.setFont(display_font(7, 1.5))
            p.setPen(QColor(T["aqua"]))
            p.drawText(QRectF(0, y, self.width(), 22), Qt.AlignLeft | Qt.AlignVCenter, title)
            y += 22
            for name, v, color, pick in rows:
                p.setFont(body_font(13, QFont.DemiBold if pick else QFont.Normal))
                p.setPen(QColor(T["text"] if pick else T["muted"]))
                p.drawText(QRectF(0, y, 110, 22), Qt.AlignLeft | Qt.AlignVCenter, name)
                p.drawText(QRectF(self.width() - 44, y, 44, 22), Qt.AlignRight | Qt.AlignVCenter, f"{round(v * 100)}%")
                track = QRectF(116, y + 8, self.width() - 170, 6)
                p.fillPath(rounded(track, 3), QColor(T["track"]))
                if v > 0:
                    p.fillPath(rounded(QRectF(track.left(), track.top(), max(6.0, track.width() * v), 6), 3),
                               QColor(T[color]))
                y += 22


class ImageBox(QWidget):
    def __init__(self, tag, placeholder):
        super().__init__()
        self.tag, self.placeholder, self.pix = tag, placeholder, None
        self.setSizePolicy(QSizePolicy.Expanding, QSizePolicy.Fixed)
        self.setFixedHeight(212)

    def set_jpeg(self, data):
        self.pix = None
        if data:
            pm = QPixmap()
            pm.loadFromData(data, "JPG")
            self.pix = pm
        self.update()

    def paintEvent(self, e):
        p = QPainter(self)
        p.setRenderHints(QPainter.Antialiasing | QPainter.SmoothPixmapTransform | QPainter.TextAntialiasing)
        r = QRectF(self.rect()).adjusted(0.5, 0.5, -0.5, -0.5)
        path = rounded(r, 16)
        p.save()
        p.setClipPath(path)
        if self.pix and not self.pix.isNull():
            scaled = self.pix.scaled(self.size() * self.devicePixelRatioF(), Qt.KeepAspectRatioByExpanding,
                                     Qt.SmoothTransformation)
            scaled.setDevicePixelRatio(self.devicePixelRatioF())
            sz = scaled.deviceIndependentSize()
            p.drawPixmap(QPointF((r.width() - sz.width()) / 2, (r.height() - sz.height()) / 2), scaled)
            sheen = QLinearGradient(r.topLeft(), r.bottomRight())
            sheen.setColorAt(0, QColor(255, 255, 255, 34))
            sheen.setColorAt(0.4, QColor(255, 255, 255, 0))
            p.fillRect(r, sheen)
        else:
            g = QLinearGradient(r.topLeft(), r.bottomRight())
            g.setColorAt(0, QColor(58, 72, 86, 150))
            g.setColorAt(0.6, QColor(20, 25, 32, 200))
            g.setColorAt(1, QColor(14, 38, 48, 170))
            p.fillRect(r, g)
            p.setFont(display_font(8, 1.5))
            p.setPen(QColor(T["faint"]))
            p.drawText(r, Qt.AlignCenter, self.placeholder)
        p.restore()
        p.setPen(QPen(QColor(255, 255, 255, 38), 1))
        p.setBrush(Qt.NoBrush)
        p.drawPath(path)
        p.setFont(display_font(7, 1.5))
        tw = p.fontMetrics().horizontalAdvance(self.tag.upper()) + 20
        pill = QRectF(10, r.height() - 30, tw, 20)
        p.fillPath(rounded(pill, 10), QColor(5, 8, 11, 190))
        p.setPen(QColor(T["text"]))
        p.drawText(pill, Qt.AlignCenter, self.tag)


class Stat(QWidget):
    """A borderless figure: coloured caption, big number, quiet detail line."""

    def __init__(self, key):
        super().__init__()
        self.key = key
        lay = QVBoxLayout(self)
        lay.setContentsMargins(0, 0, 0, 0)
        lay.setSpacing(3)
        self.caption, self.value, self.sub = label("", "StatLabel"), label("", "StatValue"), label("", "Sub")
        for w in (self.caption, self.value, self.sub):
            lay.addWidget(w)

    def set(self, caption, value, sub, tip=""):
        self.caption.setText(f"{dot(self.key, 7)}&nbsp; {caption.upper()}")
        self.value.setText(value.upper())
        self.sub.setText(sub)
        self.setToolTip(tip)


# ---------------------------------------------------------------- dialogs
def style_buttons(btns):
    for which, name, text in ((QDialogButtonBox.Save, "PillAqua", "SAVE"), (QDialogButtonBox.Cancel, "Pill", "CANCEL")):
        b = btns.button(which)
        b.setObjectName(name)
        b.setText(text)
        b.setCursor(Qt.PointingHandCursor)


def form_label(text):
    w = label(text.upper(), "StatLabel")
    w.setMinimumHeight(36)
    w.setAlignment(Qt.AlignRight | Qt.AlignVCenter)
    return w


class GoalDialog(QDialog):
    def __init__(self, parent, goal_secs):
        super().__init__(parent)
        self.setWindowTitle("Daily goal")
        lay = QVBoxLayout(self)
        lay.setContentsMargins(22, 20, 22, 18)
        lay.setSpacing(14)
        lay.addWidget(section("Study goal per day"))
        row = QHBoxLayout()
        self.h = QSpinBox()
        self.h.setRange(0, 16)
        self.h.setValue(int(goal_secs // 3600))
        self.h.setSuffix(" h")
        self.m = QComboBox()
        self.m.addItems(["0 m", "15 m", "30 m", "45 m"])
        self.m.setCurrentIndex(int(goal_secs % 3600 // 60 // 15))
        row.addWidget(self.h)
        row.addWidget(self.m)
        row.addStretch()
        lay.addLayout(row)
        btns = QDialogButtonBox(QDialogButtonBox.Save | QDialogButtonBox.Cancel)
        style_buttons(btns)
        btns.accepted.connect(self.accept)
        btns.rejected.connect(self.reject)
        lay.addWidget(btns)

    def secs(self):
        return self.h.value() * 3600 + self.m.currentIndex() * 15 * 60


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
        self.setMinimumWidth(560)
        outer = QVBoxLayout(self)
        outer.setContentsMargins(24, 22, 24, 20)
        outer.setSpacing(12)
        outer.addWidget(label("SETTINGS", "Brand"))
        if first_run:
            outer.addWidget(label("Welcome! Paste your Jev API key from TypeSafe AI to start tracking. "
                                  "Everything else can stay as it is.", "Sub", wrap=True))
        outer.addSpacing(4)
        form = QFormLayout()
        form.setLabelAlignment(Qt.AlignRight | Qt.AlignVCenter)
        form.setHorizontalSpacing(16)
        form.setVerticalSpacing(12)
        outer.addLayout(form)
        row_label = form_label

        key_row = QHBoxLayout()
        self.key = QLineEdit(api_key or "")
        self.key.setEchoMode(QLineEdit.Password)
        self.key.setPlaceholderText("apikey_…")
        show = QCheckBox("Show")
        show.toggled.connect(lambda on: self.key.setEchoMode(QLineEdit.Normal if on else QLineEdit.Password))
        key_row.addWidget(self.key)
        key_row.addWidget(show)
        form.addRow(row_label("Jev API key"), key_row)
        get_key = label('<a href="https://typesafe.ai" style="color:%s">Get a key from TypeSafe AI</a>'
                        ' · stored only on this PC' % T["aqua"], "Faint")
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
        form.addRow(row_label("Webcam"), cam_row)

        self.subjects = QPlainTextEdit(cfg["study_subjects"])
        self.subjects.setFixedHeight(72)
        form.addRow(row_label("What you study"), self.subjects)

        idle_row = QHBoxLayout()
        self.idle = QSpinBox()
        self.idle.setRange(1, 60)
        self.idle.setSuffix(" min")
        self.idle.setValue(max(1, round(cfg["idle_phone_seconds"] / 60)))
        idle_row.addWidget(self.idle)
        idle_row.addWidget(label("at the desk with no input counts as phone time", "Faint"))
        idle_row.addStretch()
        form.addRow(row_label("Idle"), idle_row)

        self.study_apps = QLineEdit(", ".join(cfg["always_study_apps"]))
        self.study_apps.setPlaceholderText("e.g. Anki.exe, SumatraPDF.exe")
        form.addRow(row_label("Always studying"), self.study_apps)
        self.distract_apps = QLineEdit(", ".join(cfg["always_distracting_apps"]))
        self.distract_apps.setPlaceholderText("e.g. Discord.exe, Steam.exe")
        form.addRow(row_label("Always distracted"), self.distract_apps)

        self.autostart = QCheckBox("Start Study Tracker when I sign in to Windows")
        self.autostart.setChecked(autostart_enabled())
        form.addRow("", self.autostart)

        bottom = QHBoxLayout()
        folder = QPushButton("OPEN DATA FOLDER")
        folder.setObjectName("Pill")
        folder.clicked.connect(lambda: QDesktopServices.openUrl(QUrl.fromLocalFile(str(core.APP_DIR))))
        bottom.addWidget(folder)
        bottom.addStretch()
        btns = QDialogButtonBox(QDialogButtonBox.Save | QDialogButtonBox.Cancel)
        style_buttons(btns)
        btns.accepted.connect(self.accept)
        btns.rejected.connect(self.reject)
        bottom.addWidget(btns)
        outer.addSpacing(8)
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


# ---------------------------------------------------------------- icons
def dot_icon(color, size=64):
    pm = QPixmap(size, size)
    pm.fill(Qt.transparent)
    p = QPainter(pm)
    p.setRenderHint(QPainter.Antialiasing)
    g = QRadialGradient(QPointF(size * 0.4, size * 0.32), size * 0.6)
    g.setColorAt(0, QColor(color).lighter(160))
    g.setColorAt(1, QColor(color))
    p.setBrush(g)
    p.setPen(QPen(QColor("#0b0f14"), size * 0.07))
    m = size * 0.1
    p.drawEllipse(QRectF(m, m, size - 2 * m, size - 2 * m))
    p.end()
    return QIcon(pm)


def app_icon():
    pm = QPixmap(256, 256)
    pm.fill(Qt.transparent)
    p = QPainter(pm)
    p.setRenderHint(QPainter.Antialiasing)
    body = QRectF(8, 8, 240, 240)
    g = QLinearGradient(0, 8, 0, 248)
    g.setColorAt(0, QColor("#3a4452"))
    g.setColorAt(0.5, QColor("#161b22"))
    g.setColorAt(1, QColor("#06080b"))
    p.fillPath(rounded(body, 60), g)
    p.setPen(QPen(QColor(255, 255, 255, 60), 3))
    p.drawPath(rounded(body.adjusted(1.5, 1.5, -1.5, -1.5), 58))
    ring = QRectF(58, 58, 140, 140)
    p.setPen(QPen(QColor("#05070a"), 24, Qt.SolidLine, Qt.RoundCap))
    p.drawEllipse(ring)
    cg = QConicalGradient(QPointF(128, 128), 90)
    cg.setColorAt(0, QColor(T["aqua"]))
    cg.setColorAt(1, QColor(T["iris_a"]))
    p.setPen(QPen(cg, 24, Qt.SolidLine, Qt.RoundCap))
    p.drawArc(ring, 90 * 16, -270 * 16)
    p.setPen(Qt.NoPen)
    p.setBrush(QColor(T["aqua"]))
    p.drawEllipse(QPointF(128, 128), 16, 16)
    p.end()
    return QIcon(pm)


# ---------------------------------------------------------------- main window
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
        self.where_text = ""
        self.setWindowTitle(core.APP_NAME)
        self.setWindowIcon(app_icon())
        self.setMinimumSize(1040, 760)
        self.resize(1200, 800)

        root = QWidget()
        root.setObjectName("Root")
        self.setCentralWidget(root)
        page = QVBoxLayout(root)
        page.setContentsMargins(32, 22, 32, 22)
        page.setSpacing(16)

        # top bar: brand left, day picker right
        head = QHBoxLayout()
        logo = QLabel()
        logo.setPixmap(app_icon().pixmap(26, 26))
        head.addWidget(logo)
        head.addSpacing(8)
        head.addWidget(label("STUDY·TRACKER", "Brand"))
        head.addStretch()
        self.prev_btn = QPushButton("‹")
        self.next_btn = QPushButton("›")
        for b in (self.prev_btn, self.next_btn):
            b.setObjectName("Nav")
            b.setCursor(Qt.PointingHandCursor)
        self.day_label = label("TODAY", "Crumb")
        self.day_label.setAlignment(Qt.AlignCenter)
        head.addWidget(self.prev_btn)
        head.addWidget(self.day_label)
        head.addWidget(self.next_btn)
        page.addLayout(head)
        self.prev_btn.clicked.connect(lambda: self.set_day(self.day - timedelta(days=1)))
        self.next_btn.clicked.connect(lambda: self.set_day(self.day + timedelta(days=1)))

        # main: the dial and week on the left, what's happening now on the right
        main = QHBoxLayout()
        main.setSpacing(44)
        left = QVBoxLayout()
        left.setSpacing(10)
        self.dial = Dial()
        self.dial.clicked.connect(self.edit_goal)
        left.addWidget(self.dial, 1)
        left.addSpacing(6)
        week_head = QHBoxLayout()
        week_head.addWidget(section("Last 7 days"))
        week_head.addStretch()
        self.goal_key = label("", "Legend")
        week_head.addWidget(self.goal_key)
        left.addLayout(week_head)
        self.week = WeekChart()
        self.week.daySelected.connect(self.set_day)
        left.addWidget(self.week)
        left_w = QWidget()
        left_w.setLayout(left)
        left_w.setFixedWidth(340)
        left.setContentsMargins(0, 0, 0, 0)
        main.addWidget(left_w)

        right = QVBoxLayout()
        right.setContentsMargins(0, 8, 0, 0)
        right.setSpacing(8)
        right.addWidget(section("Right now"))
        vr = QHBoxLayout()
        vr.setSpacing(12)
        self.verdict_dot = label()
        self.verdict = label("—", "Verdict")
        vr.addWidget(self.verdict_dot)
        vr.addWidget(self.verdict)
        vr.addStretch()
        right.addLayout(vr)
        self.where = label("", "Where")
        self.where.setTextFormat(Qt.PlainText)
        self.where.setSizePolicy(QSizePolicy.Ignored, QSizePolicy.Preferred)
        right.addWidget(self.where)
        self.key_btn = QPushButton("ADD API KEY")
        self.key_btn.setObjectName("PillAqua")
        self.key_btn.setCursor(Qt.PointingHandCursor)
        self.key_btn.clicked.connect(lambda: self.open_settings(first_run=not self.tracker.api_key))
        self.key_btn.hide()
        right.addWidget(self.key_btn, 0, Qt.AlignLeft)
        self.err = label("", "Err", wrap=True)
        self.err.setTextFormat(Qt.PlainText)
        right.addWidget(self.err)
        right.addSpacing(6)
        self.shots = QWidget()
        shots = QHBoxLayout(self.shots)
        shots.setContentsMargins(0, 0, 0, 0)
        shots.setSpacing(12)
        self.img_screen = ImageBox("Screen", "No screenshot yet")
        self.img_cam = ImageBox("Webcam", "No webcam")
        shots.addWidget(self.img_screen, 16)
        shots.addWidget(self.img_cam, 10)
        right.addWidget(self.shots)
        self.meters = Meters()
        self.meters.hide()
        right.addWidget(self.meters)
        self.why_btn = QPushButton("▸  How Jev classified it")
        self.why_btn.setObjectName("Link")
        self.why_btn.setCursor(Qt.PointingHandCursor)
        self.why_btn.clicked.connect(self.toggle_why)
        right.addWidget(self.why_btn, 0, Qt.AlignLeft)
        right.addStretch()
        stats = QHBoxLayout()
        stats.setSpacing(28)
        self.stats = {k: Stat(k) for k in ("distracted", "phone", "away", "looking_away")}
        for s in self.stats.values():
            stats.addWidget(s, 1)
        right.addLayout(stats)
        main.addLayout(right, 1)
        page.addLayout(main, 1)

        # the day as one glossy strip
        day_head = QHBoxLayout()
        day_head.addWidget(section("Through the day"))
        day_head.addStretch()
        self.legend = label("", "Legend")
        day_head.addWidget(self.legend)
        page.addSpacing(4)
        page.addLayout(day_head)
        self.timeline = Timeline()
        page.addWidget(self.timeline)

        # console capsule: spend on the left, pause in the middle, webcam + settings on the right
        console = QFrame()
        console.setObjectName("Console")
        console.setFixedHeight(80)
        cl = QHBoxLayout(console)
        cl.setContentsMargins(30, 8, 22, 8)
        cl.setSpacing(12)
        info = QVBoxLayout()
        info.setSpacing(0)
        self.foot = label("", "Sub")
        info.addStretch()
        info.addWidget(self.foot)
        info.addWidget(label("Images go to Jev only when something changes and are never saved", "Faint"))
        info.addStretch()
        info_w = QWidget()
        info_w.setLayout(info)
        cl.addWidget(info_w, 1)
        self.pause_btn = QPushButton()
        self.pause_btn.setObjectName("Round")
        self.pause_btn.setCursor(Qt.PointingHandCursor)
        self.pause_btn.setIconSize(QSize(24, 24))
        self.pause_btn.clicked.connect(self.toggle_pause)
        cl.addWidget(self.pause_btn)
        tools = QHBoxLayout()
        tools.setSpacing(12)
        tools.addStretch()
        self.cam_btn = QPushButton("  WEBCAM")
        self.cam_btn.setObjectName("Pill")
        self.cam_btn.setCheckable(True)
        self.cam_btn.setCursor(Qt.PointingHandCursor)
        self.cam_btn.setIcon(icon("cam", T["muted"], "#03202c", 18))
        self.cam_btn.setIconSize(QSize(18, 18))
        self.cam_btn.setChecked(bool(self.cfg["use_webcam"]))
        self.cam_btn.setToolTip("Use the webcam to spot phone use and breaks. Off = screen only.")
        self.cam_btn.toggled.connect(self.set_webcam)
        tools.addWidget(self.cam_btn)
        settings_btn = QPushButton()
        settings_btn.setObjectName("RoundSmall")
        settings_btn.setCursor(Qt.PointingHandCursor)
        settings_btn.setIcon(icon("tune", T["text"], size=18))
        settings_btn.setIconSize(QSize(18, 18))
        settings_btn.setToolTip("Settings")
        settings_btn.clicked.connect(self.open_settings)
        tools.addWidget(settings_btn)
        tools_w = QWidget()
        tools_w.setLayout(tools)
        tools.setContentsMargins(0, 0, 0, 0)
        cl.addWidget(tools_w, 1)
        page.addSpacing(4)
        page.addWidget(console)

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
        self.set_day(date.today())
        self.tick()

    # -------------------------------------------------- actions
    def set_day(self, d):
        today = date.today()
        self.day = min(d, today)
        self.follow_today = self.day == today
        if self.day == today:
            text = "Today"
        elif self.day == today - timedelta(days=1):
            text = "Yesterday"
        else:
            text = self.day.strftime("%a %b %d").replace(" 0", " ")
        self.day_label.setText(text.upper())
        self.next_btn.setEnabled(self.day < today)
        self.refresh_summary()

    def toggle_pause(self):
        self.tracker.paused = not self.tracker.paused
        self.tick()

    def set_webcam(self, on):
        on = bool(on)
        for w in (self.cam_btn, self.act_cam):
            if w.isChecked() != on:
                w.blockSignals(True)
                w.setChecked(on)
                w.blockSignals(False)
        if self.cfg["use_webcam"] != on:
            self.cfg["use_webcam"] = on
            self.save_cfg()
        self.tick()

    def save_cfg(self):
        core.save_config({k: v for k, v in self.cfg.items() if v != core.DEFAULTS.get(k)})

    def toggle_why(self):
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
        today = self.day == date.today()
        caption = "STUDIED TODAY" if today else "STUDIED"
        self.dial.set_data(t["studying"], s["goal_secs"],
                           round(100 * t["studying"] / tracked) if tracked else None, caption)
        self.legend.setText("&nbsp;&nbsp;&nbsp;&nbsp;".join(
            f"{dot(l, 7)}&nbsp; {NAMES[l].upper()} {num(f'{round(100 * t[l] / tracked)}%')}"
            for l in LABELS if tracked and t[l] / tracked >= 0.005))

        plural = lambda n, w: f"{n} {w}" + ("" if n == 1 else "s")
        top = s["top_distract"]
        top_tip = "<br>".join(f"{app_name(a)} &nbsp;<b>{fmt_dur(secs)}</b>" for a, secs in top)
        self.stats["distracted"].set("Distracted", fmt_dur(t["distracted"]),
                                     f"mostly {app_name(top[0][0])}" if top else "nothing yet, nice",
                                     f"<b>Top distractions</b><br>{top_tip}" if top else "")
        self.stats["phone"].set("On phone", fmt_dur(t["phone"]), plural(len(s["phone_pickups"]), "pickup"))
        self.stats["away"].set("Left desk", f"{len(s['left_desk'])}×", f"{fmt_dur(t['away'])} away",
                               f"Breaks of {self.cfg['left_desk_min_seconds']}s or more")
        self.stats["looking_away"].set("Looked away", f"{len(s['looked_away'])}×", f"{fmt_dur(t['looking_away'])} total",
                                       f"Stretches of {self.cfg['looked_away_min_seconds'] // 60} min or more")

        self.timeline.set_data(s["segments"], "No data yet today" if today else "No data for this day")
        self.week.set_data(s["week"], s["goal_secs"], self.day)
        self.goal_key.setText(f"<span style='color:{T['edge_light']}'>- - -</span>&nbsp; GOAL {num(fmt_dur(s['goal_secs']))}")
        self.foot.setText(f"{s['calls']} Jev checks · ≈ ${s['usd']:.3f} {'today' if today else 'that day'}")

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
        name = {"nokey": "No API key", "paused": "Paused", None: "Starting…"}.get(state) or NAMES[state]
        color = T[state] if state in LABELS else T["muted"]
        self.verdict_dot.setText(dot(color, 15))
        self.verdict.setText(name.upper())
        paused = self.tracker.paused
        self.pause_btn.setIcon(icon("play" if paused else "pause", T["aqua"] if paused else T["text"], size=24))
        self.pause_btn.setToolTip("Resume tracking" if paused else "Pause tracking")
        self.pause_btn.setEnabled(bool(self.tracker.api_key))
        self.act_pause.setText("Resume tracking" if paused else "Pause tracking")

        if state == "nokey":
            self.set_where("Add your Jev API key to start tracking")
        elif state == "paused":
            self.set_where("Tracking is paused and the webcam is off")
        elif last and state in LABELS:
            if last["idle_phone_secs"] and state == "phone":
                self.set_where(f"No keyboard or mouse for {fmt_dur(last['idle_phone_secs'])} at the desk")
            else:
                self.set_where(f"{app_name(last['app'])} · {last['title']}")
        else:
            self.set_where("")
        self.where.setToolTip(last["title"] if last else "")
        self.err.setText(st["error"] or "")
        self.err.setVisible(bool(st["error"]))
        self.key_btn.setVisible(state == "nokey" or "API key" in (st["error"] or ""))
        self.img_cam.setVisible(bool(self.cfg["use_webcam"]))

        check = st["last_check"]
        key = None if (paused or not check) else check["ts"]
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
        self.setWindowTitle(f"{DOTS.get(state, '⚪')} {clock} — Study Tracker")
        self.tray.setToolTip(f"Study Tracker — {name}\nStudied today: {fmt_dur(secs)}")
        if self._tray_state != state:
            self._tray_state = state
            self.tray.setIcon(dot_icon(color))

    def set_where(self, text):
        self.where_text = text
        self.where.setText(self.where.fontMetrics().elidedText(text, Qt.ElideRight, max(40, self.where.width())))

    def resizeEvent(self, e):
        super().resizeEvent(e)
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
        groups.append((f"Checked {when} · {', '.join(check['reasons'])}", []))
        self.meters.set_data(groups)


# ---------------------------------------------------------------- entry point
def main():
    QApplication.setHighDpiScaleFactorRoundingPolicy(Qt.HighDpiScaleFactorRoundingPolicy.PassThrough)
    ctypes.windll.shell32.SetCurrentProcessExplicitAppUserModelID("StudyTracker.App")
    app = QApplication(sys.argv)
    app.setApplicationName(core.APP_NAME)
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
