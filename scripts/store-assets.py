"""Imágenes del paquete de la Microsoft Store, a partir del isotipo.

Uso: uv run --with resvg-py --with pillow python scripts/store-assets.py
"""
import io
from pathlib import Path

import resvg_py
from PIL import Image, ImageDraw

ROOT = Path(__file__).resolve().parent.parent
OUT = ROOT / "resources/store/Assets"
NAVY = (0x0B, 0x16, 0x26, 255)
SVG = (ROOT / "resources/brand/isotipo.svg").read_text(encoding="utf-8")


def isotipo(height):
    png = resvg_py.svg_to_bytes(svg_string=SVG, height=height * 4, width=round(height * 4 * 542 / 512))
    image = Image.open(io.BytesIO(bytes(png))).convert("RGBA")
    return image.resize((round(height * 542 / 512), height), Image.LANCZOS)


def tile(width, height, share, rounded=False):
    """El isotipo centrado; `share` es su alto respecto al del mosaico."""
    if rounded:
        big = Image.new("RGBA", (width * 4, height * 4), (0, 0, 0, 0))
        ImageDraw.Draw(big).rounded_rectangle((0, 0, width * 4 - 1, height * 4 - 1), radius=width * 4 * 0.2, fill=NAVY)
        image = big.resize((width, height), Image.LANCZOS)
    else:
        image = Image.new("RGBA", (width, height), NAVY)
    mark = isotipo(round(height * share))
    image.alpha_composite(mark, ((width - mark.width) // 2, (height - mark.height) // 2))
    return image


OUT.mkdir(parents=True, exist_ok=True)
for name, (w, h), share in [
    ("StoreLogo", (50, 50), 0.62),
    ("Square44x44Logo", (44, 44), 0.66),
    ("Square71x71Logo", (71, 71), 0.5),
    ("Square150x150Logo", (150, 150), 0.42),
    ("Square310x310Logo", (310, 310), 0.42),
    ("Wide310x150Logo", (310, 150), 0.46),
]:
    for scale in (100, 200, 400):
        size = (round(w * scale / 100), round(h * scale / 100))
        tile(*size, share, rounded=name == "Square44x44Logo").save(OUT / f"{name}.scale-{scale}.png", optimize=True)
# La barra de tareas y el menú Inicio usan estos, sin placa de color detrás.
for size in (16, 24, 32, 48, 256):
    for suffix in ("", "_altform-unplated", "_altform-lightunplated"):
        tile(size, size, 0.7, rounded=True).save(OUT / f"Square44x44Logo.targetsize-{size}{suffix}.png", optimize=True)
# Icono de la ficha de la Store (se sube a mano en el Centro de partners).
tile(300, 300, 0.56).save(ROOT / "resources/store/ficha-icono-300.png", optimize=True)
