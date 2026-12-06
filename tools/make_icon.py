"""Regenerate assets/icon.ico from the icon drawn in app.py."""
import io, os, sys
sys.path.insert(0, os.path.join(os.path.dirname(__file__), ".."))
from PIL import Image
from PySide6.QtCore import QBuffer, QIODevice
from PySide6.QtWidgets import QApplication
import app

QApplication(sys.argv)
buf = QBuffer()
buf.open(QIODevice.WriteOnly)
app.app_icon().pixmap(256, 256).save(buf, "PNG")
img = Image.open(io.BytesIO(bytes(buf.data())))
out = os.path.join(os.path.dirname(__file__), "..", "assets", "icon.ico")
img.save(out, sizes=[(16, 16), (24, 24), (32, 32), (48, 48), (64, 64), (128, 128), (256, 256)])
print("wrote", os.path.abspath(out))
