#!/usr/bin/env python3
"""Pixel-level verification of yfiton headless screenshots.

shot1-popups.png: expects two notification cards in the top-right corner
(three were sent, id 2 was closed via the spec API before the shot),
and no cards on the left half of the screen.
shot2-control-center.png: expects a solid panel on the right edge with the
rest of the screen clean.
"""
import sys
from PIL import Image

BG = (30, 30, 46)  # #1e1e2e from the sway config


def close(a, b, tol=12):
    return all(abs(x - y) <= tol for x, y in zip(a, b))


def card_rows(img, x0, x1):
    """Rows in the top-right strip that contain non-background pixels."""
    rows = []
    px = img.load()
    for y in range(img.height):
        hits = sum(
            1 for x in range(x0, x1)
            if not close(px[x, y][:3], BG)
        )
        if hits > 20:
            rows.append(y)
    # group consecutive rows into blocks
    blocks = []
    for y in rows:
        if blocks and y - blocks[-1][-1] <= 2:
            blocks[-1].append(y)
        else:
            blocks.append([y])
    return blocks


def main(path, kind):
    img = Image.open(path).convert("RGB")
    w, h = img.size
    print(f"{path}: {w}x{h}")

    if kind == "popups":
        # Right quarter of the screen, top third: where popups live.
        blocks = card_rows(img, w - w // 4, w - 10)
        print(f"card blocks found: {len(blocks)} (heights: {[len(b) for b in blocks]})")
        assert len(blocks) == 2, f"expected 2 cards (id 2 closed), got {len(blocks)}"
        assert all(len(b) > 30 for b in blocks), "cards look too thin"
        # Left half of the screen must be clean background.
        px = img.load()
        stray = sum(
            1
            for y in range(0, h // 3)
            for x in range(0, w // 2)
            if not close(px[x, y][:3], BG)
        )
        assert stray < 50, f"left half is dirty: {stray} stray pixels"
        print("OK: two popup cards top-right, left half clean")

    elif kind == "spec":
        # Four cards: critical, low, synchronous volume (replaced, 85%),
        # and the mail card with action buttons. The transient one has
        # auto-closed by screenshot time.
        blocks = card_rows(img, w - w // 4, w - 10)
        print(f"card blocks found: {len(blocks)} (heights: {[len(b) for b in blocks]})")
        assert len(blocks) == 4, f"expected 4 cards, got {len(blocks)}"
        px = img.load()
        stray = sum(
            1
            for y in range(0, h // 3)
            for x in range(0, w // 2)
            if not close(px[x, y][:3], BG)
        )
        assert stray < 50, f"left half is dirty: {stray} stray pixels"
        print("OK: four spec cards top-right, transient auto-closed")

    elif kind == "cc":
        # Panel on the right edge: a tall solid block, wider than a popup.
        blocks = card_rows(img, w - w // 4, w - 10)
        print(f"blocks found: {len(blocks)} (heights: {[len(b) for b in blocks]})")
        assert len(blocks) == 1, f"expected one panel block, got {len(blocks)}"
        assert len(blocks[0]) > h // 3, "control center panel too short"
        px = img.load()
        stray = sum(
            1
            for y in range(0, h)
            for x in range(0, w // 2)
            if not close(px[x, y][:3], BG)
        )
        assert stray < 50, f"left half is dirty: {stray} stray pixels"
        print("OK: control center panel on the right edge")


if __name__ == "__main__":
    main(sys.argv[1], sys.argv[2])
