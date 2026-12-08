"""Synthetic test images: a white page with text-like lines, warped onto a background."""

from __future__ import annotations

import cv2
import numpy as np


def make_page(w: int = 1240, h: int = 1754, angle: float = 0.0, seed: int = 0) -> np.ndarray:
    """A4-ish page (BGR) with lines of 'words' (black bars) at a small text angle."""
    rng = np.random.default_rng(seed)
    page = np.full((h, w, 3), 250, np.uint8)
    margin = int(w * 0.1)
    y = margin
    line_h = 18
    while y < h - margin:
        x = margin
        while x < w - margin:
            word = int(rng.integers(30, 120))
            if x + word > w - margin:
                break
            cv2.rectangle(page, (x, y), (x + word, y + line_h - 6), (20, 20, 20), -1)
            x += word + int(rng.integers(12, 22))
        y += line_h + 14
    if angle:
        m = cv2.getRotationMatrix2D((w / 2, h / 2), angle, 1.0)
        page = cv2.warpAffine(page, m, (w, h), borderValue=(250, 250, 250))
    return page


def make_spread(seed: int = 0, rules=(), left_falloff: float = 0.0, fold_depth: float = 0.45) -> np.ndarray:
    """Two pages side by side with a dark gutter shadow in between (landscape).

    rules: x positions (fraction of the spread width) of strong full-height printed column rules.
    left_falloff: darken the left page towards its outer edge (0.25 = 25 % darker), like a book
    lying at an angle to the light.
    """
    left = make_page(seed=seed)
    right = make_page(seed=seed + 1)
    spread = np.hstack([left, right])
    h, w = spread.shape[:2]
    for r in rules:  # thick black rules from top to bottom margin, like a phone book column rule
        x = int(r * w)
        cv2.rectangle(spread, (x - 4, int(h * 0.04)), (x + 4, int(h * 0.96)), (10, 10, 10), -1)
    spread = spread.astype(np.float32)
    x = np.arange(w, dtype=np.float32)
    shade = 1.0 - fold_depth * np.exp(-(((x - w / 2) / (w * 0.012)) ** 2))
    if left_falloff:
        shade *= np.where(x < w / 2, 1.0 - left_falloff * (1.0 - x / (w / 2)), 1.0)
    spread *= shade[None, :, None]
    return spread.clip(0, 255).astype(np.uint8)


def place(page: np.ndarray, frame=(3456, 4608), corners=None, background: str = "dark", gradient: bool = True, seed: int = 0):
    """Warp `page` into a camera frame at `corners` (pixels, TL TR BR BL).

    Returns (frame_bgr, corners_normalized).
    """
    fh, fw = frame
    rng = np.random.default_rng(seed)
    if background == "dark":
        bg = rng.normal(28, 6, (fh, fw, 3)).clip(0, 255).astype(np.uint8)
    else:  # light, colorful desk with a pattern
        bg = np.zeros((fh, fw, 3), np.uint8)
        bg[:] = (150, 180, 200)  # beige (BGR)
        for _ in range(400):
            c = (int(rng.integers(0, fw)), int(rng.integers(0, fh)))
            cv2.circle(bg, c, int(rng.integers(10, 40)), (120, 160, 190), -1)
    ph, pw = page.shape[:2]
    if corners is None:
        corners = np.array([[1350, 300], [3350, 380], [3300, 3220], [1290, 3150]], np.float32)  # portrait, A4-ish
    src = np.array([[0, 0], [pw - 1, 0], [pw - 1, ph - 1], [0, ph - 1]], np.float32)
    m = cv2.getPerspectiveTransform(src, np.asarray(corners, np.float32))
    warped = cv2.warpPerspective(page, m, (fw, fh))
    mask = cv2.warpPerspective(np.full((ph, pw), 255, np.uint8), m, (fw, fh))
    out = bg.copy()
    out[mask > 0] = warped[mask > 0]
    if gradient:  # LED hotspot + fall-off
        yy, xx = np.mgrid[0:fh, 0:fw].astype(np.float32)
        d = np.sqrt(((xx - fw * 0.5) / fw) ** 2 + ((yy - fh * 0.45) / fh) ** 2)
        light = (1.05 - 0.55 * d).clip(0.5, 1.1)
        out = (out.astype(np.float32) * light[:, :, None]).clip(0, 255).astype(np.uint8)
    norm = np.asarray(corners, np.float64) / np.array([fw - 1, fh - 1])
    return out, norm


SKIN = (126, 136, 217)  # BGR of a lit finger (Lab ~ 165/158/146, measured on real shots)
SKIN_SHADE = (89, 98, 180)  # shaded side of a finger
TAB_RED = (59, 61, 244)  # printed red register tab (Lab ~ 140/196/172)


def add_finger(page: np.ndarray, side: str = "left", cy: float = 0.45, length: float = 0.09, width: float = 0.05):
    """Draw a finger coming in from the page edge (an ellipse with a shaded half)."""
    h, w = page.shape[:2]
    cx = 0 if side == "left" else w - 1
    axes = (int(w * length), int(h * width / 2 * 1.4))
    cv2.ellipse(page, (cx, int(h * cy)), axes, 0, 0, 360, SKIN, -1)
    cv2.ellipse(page, (cx, int(h * cy) + axes[1] // 2), (axes[0], axes[1] // 2), 0, 0, 360, SKIN_SHADE, -1)
    cv2.ellipse(page, (cx, int(h * cy)), (int(axes[0] * 0.9), int(axes[1] * 0.9)), 0, 0, 360, SKIN, -1)
    return page


def colored(page: np.ndarray, paper=(90, 215, 245), ink=(20, 20, 20), invert: bool = False) -> np.ndarray:
    """Recolor a make_page() page: paper color (BGR, default phone-book yellow) and ink color.
    invert: light lettering (ink) on the colored paper instead of dark."""
    textmask = page[:, :, 0] < 128
    out = np.empty_like(page)
    out[:] = paper
    out[textmask] = (250, 250, 250) if invert else ink
    return out


def text_page(w: int = 2000, h: int = 2800, rows: tuple[float, float] = (0.07, 0.93), seed: int = 0) -> np.ndarray:
    """Gray page with real (thin-stroke) text at camera resolution, lines between `rows`
    (fractions of the height). Used where stroke width matters (blur measure)."""
    rng = np.random.default_rng(seed)
    page = np.full((h, w), 245, np.uint8)
    words = ["Telefon", "GmbH", "Strasse", "0 61 03", "Mueller", "Fax", "Dreieich", "Elektro"]
    font = cv2.FONT_HERSHEY_SIMPLEX
    y = int(h * rows[0])
    while y < h * rows[1]:
        x = int(w * 0.1)
        while x < w * 0.8:
            t = words[int(rng.integers(len(words)))]
            cv2.putText(page, t, (x, y), font, 1.0, 20, 2, cv2.LINE_AA)
            x += cv2.getTextSize(t, font, 1.0, 2)[0][0] + 25
        y += 42
    return page
