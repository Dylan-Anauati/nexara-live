#!/usr/bin/env python3
"""Genera resources/AppIcon.ico de NEXARA LIVE: una «N» con un punto de directo.

Requiere Pillow. Uso: python scripts/make-icon.py [preview.png]
"""
import sys
from pathlib import Path

from PIL import Image, ImageDraw

SIZE, SS = 1024, 4
VIOLET, CYAN, RED, BACK = (139, 92, 246), (34, 211, 238), (255, 59, 92), (13, 14, 24)


def draw() -> Image.Image:
    s = SIZE * SS
    box = lambda *v: tuple(round(x * SS) for x in v)
    img = Image.new("RGBA", (s, s), (0, 0, 0, 0))
    ImageDraw.Draw(img).rounded_rectangle(box(32, 32, 992, 992), radius=220 * SS, fill=BACK + (255,))
    # La «N»: dos barras y una diagonal, con un degradado de violeta a cian.
    mask = Image.new("L", (s, s), 0)
    d = ImageDraw.Draw(mask)
    d.rounded_rectangle(box(236, 250, 376, 774), radius=36 * SS, fill=255)
    d.rounded_rectangle(box(648, 420, 788, 774), radius=36 * SS, fill=255)
    d.polygon([box(252, 258), box(392, 258), box(772, 766), box(632, 766)], fill=255)
    ramp = Image.linear_gradient("L").rotate(90).resize((s, s))
    fill = Image.composite(Image.new("RGB", (s, s), CYAN), Image.new("RGB", (s, s), VIOLET), ramp)
    img.paste(fill, (0, 0), mask)
    ImageDraw.Draw(img).ellipse(box(634, 228, 802, 396), fill=RED + (255,))
    return img.resize((SIZE, SIZE), Image.LANCZOS)


def main() -> None:
    master = draw()
    if len(sys.argv) > 1:
        master.save(sys.argv[1])
        return
    ico = Path(__file__).resolve().parent.parent / "resources" / "AppIcon.ico"
    master.save(ico, sizes=[(n, n) for n in (16, 20, 24, 32, 40, 48, 64, 128, 256)])
    print(f"Listo: {ico}")


if __name__ == "__main__":
    main()
