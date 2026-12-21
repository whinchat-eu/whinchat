#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-3.0-or-later
"""Generate the 64x64 contact-card picture sent before a shared contact.

Standard library only; the output is deterministic. Writes the PNG as base64
(one line) to crates/whinchat-backend-corp/src/api/share_contact_idcard.b64,
or to the path given as the first argument.

    python3 tools/gen_contact_card.py
"""
import base64
import struct
import sys
import zlib
from pathlib import Path

SIZE = 64
OUT = (
    Path(__file__).resolve().parent.parent
    / "crates/whinchat-backend-corp/src/api/share_contact_idcard.b64"
)

CLEAR = (0, 0, 0, 0)
CARD = (232, 238, 245, 255)
EDGE = (70, 100, 140, 255)
SHAPE = (70, 100, 140, 255)
LINE = (150, 170, 195, 255)


def rect(px, x0, y0, x1, y1, color):
    """Fill the pixels x0 <= x < x1, y0 <= y < y1."""
    for y in range(y0, y1):
        for x in range(x0, x1):
            px[y][x] = color


def draw():
    px = [[CLEAR] * SIZE for _ in range(SIZE)]
    # The card: an outline and a filled body.
    rect(px, 4, 12, 60, 52, EDGE)
    rect(px, 6, 14, 58, 50, CARD)
    # A person on the left: head and shoulders from rectangles.
    rect(px, 12, 20, 24, 32, SHAPE)
    rect(px, 10, 35, 26, 44, SHAPE)
    # Text lines on the right.
    rect(px, 31, 21, 52, 25, LINE)
    rect(px, 31, 29, 52, 33, LINE)
    rect(px, 31, 37, 46, 41, LINE)
    return px


def chunk(kind, data):
    body = kind + data
    return struct.pack(">I", len(data)) + body + struct.pack(">I", zlib.crc32(body))


def png(px):
    raw = b"".join(b"\x00" + b"".join(bytes(p) for p in row) for row in px)
    ihdr = struct.pack(">IIBBBBB", SIZE, SIZE, 8, 6, 0, 0, 0)  # 8-bit RGBA
    return (
        b"\x89PNG\r\n\x1a\n"
        + chunk(b"IHDR", ihdr)
        + chunk(b"IDAT", zlib.compress(raw, 9))
        + chunk(b"IEND", b"")
    )


def main():
    out = Path(sys.argv[1]) if len(sys.argv) > 1 else OUT
    data = png(draw())
    out.write_text(base64.b64encode(data).decode("ascii") + "\n")


if __name__ == "__main__":
    main()
