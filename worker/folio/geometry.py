"""Geometry: perspective warp, deskew, spread split, border trimming, rotation."""

from __future__ import annotations

import cv2
import numpy as np

from .log import log


def warp(img: np.ndarray, corners_norm: np.ndarray) -> np.ndarray:
    """Perspective-correct the quadrilateral to a rectangle at native resolution."""
    return warp_m(img, corners_norm)[0]


def warp_m(img: np.ndarray, corners_norm: np.ndarray) -> tuple[np.ndarray, np.ndarray]:
    """Like warp(), also returns the 3x3 matrix mapping raw pixels to output pixels."""
    h, w = img.shape[:2]
    pts = np.asarray(corners_norm, dtype=np.float64) * np.array([w - 1, h - 1])
    tl, tr, br, bl = pts
    out_w = int(round(max(np.linalg.norm(tr - tl), np.linalg.norm(br - bl))))
    out_h = int(round(max(np.linalg.norm(bl - tl), np.linalg.norm(br - tr))))
    out_w, out_h = max(out_w, 16), max(out_h, 16)
    if np.allclose(corners_norm, [[0, 0], [1, 0], [1, 1], [0, 1]], atol=1e-6):
        return img.copy(), np.eye(3)
    dst = np.array([[0, 0], [out_w - 1, 0], [out_w - 1, out_h - 1], [0, out_h - 1]], dtype=np.float32)
    m = cv2.getPerspectiveTransform(pts.astype(np.float32), dst)
    out = cv2.warpPerspective(img, m, (out_w, out_h), flags=cv2.INTER_CUBIC, borderMode=cv2.BORDER_REPLICATE)
    return out, m


def _binarize_small(gray_small: np.ndarray) -> np.ndarray:
    """Ink mask (255 = ink) of a small grayscale image."""
    th = cv2.adaptiveThreshold(gray_small, 255, cv2.ADAPTIVE_THRESH_MEAN_C, cv2.THRESH_BINARY_INV, 25, 15)
    return th


def estimate_skew(img: np.ndarray, max_angle: float = 5.0) -> float:
    """Correction angle in degrees for rotate_small_angle() (OpenCV sign convention), within +-max_angle.

    Projection-profile method: rotate the ink mask over candidate angles and pick the one
    where the horizontal row sums are most peaked (text lines align with pixel rows).
    """
    gray = img if img.ndim == 2 else cv2.cvtColor(img, cv2.COLOR_BGR2GRAY)
    h, w = gray.shape
    scale = min(1.0, 1000.0 / max(h, w))
    small = cv2.resize(gray, (max(1, int(w * scale)), max(1, int(h * scale))), interpolation=cv2.INTER_AREA)
    ink = _binarize_small(small)
    # ignore a margin so page edges/shadows do not dominate
    mh, mw = ink.shape
    ink = ink[int(mh * 0.05) : int(mh * 0.95), int(mw * 0.05) : int(mw * 0.95)]
    if ink.size == 0 or ink.mean() < 1.0:  # (almost) no ink
        return 0.0
    ch, cw = ink.shape
    center = (cw / 2.0, ch / 2.0)

    # evaluate only the central part of the rotated mask: near the borders, rotation moves ink
    # (and dark page-edge strips) in and out of the frame, which biases the score towards the
    # largest angle
    ry0, ry1 = int(ch * 0.12), int(ch * 0.88)
    rx0, rx1 = int(cw * 0.12), int(cw * 0.88)

    def sharpness(angle: float) -> float:
        m = cv2.getRotationMatrix2D(center, angle, 1.0)
        r = cv2.warpAffine(ink, m, (cw, ch), flags=cv2.INTER_NEAREST, borderValue=0)
        prof = r[ry0:ry1, rx0:rx1].sum(axis=1, dtype=np.float64)
        return float(np.sum(np.diff(prof) ** 2))

    coarse = np.arange(-max_angle, max_angle + 1e-9, 0.5)
    scores = [sharpness(a) for a in coarse]
    best = float(coarse[int(np.argmax(scores))])
    fine = np.arange(best - 0.5, best + 0.5 + 1e-9, 0.1)
    scores = [sharpness(a) for a in fine]
    best = float(fine[int(np.argmax(scores))])
    base = sharpness(0.0)
    if base > 0 and max(scores) < base * 1.02:  # no clear improvement -> leave it
        return 0.0
    return round(float(np.clip(best, -max_angle, max_angle)), 2)


def text_votes(img: np.ndarray, tile: int = 160) -> tuple[int, float, float]:
    """(number of tiles with ink, share voting horizontal, share voting vertical); see text_direction."""
    gray = img if img.ndim == 2 else cv2.cvtColor(img, cv2.COLOR_BGR2GRAY)
    h, w = gray.shape
    s = min(1.0, 1000.0 / max(h, w))
    small = cv2.resize(gray, (max(1, int(w * s)), max(1, int(h * s))), interpolation=cv2.INTER_AREA)
    ink = _binarize_small(small)

    def sharp(a: np.ndarray, axis: int) -> float:
        # smoothed over ~2 px: the profile along a text line jitters with the letter stems
        # (period 2-4 px), which must not count; lines and gaps (period >= 8 px) do
        p = cv2.GaussianBlur(a.sum(axis=axis, dtype=np.float64).reshape(1, -1), (0, 0), 2.0).ravel()
        return float(np.sum(np.diff(p) ** 2) / max(1.0, (p.mean() ** 2) * len(p)))

    # a page tilted by a few degrees smears the profile across text lines (over 160 px, 3 deg
    # shift a line by half its pitch), while the profile across columns hardly changes: each
    # direction gets its best value over small rotations of the ink mask
    ih, iw = ink.shape
    rots = [ink] + [
        cv2.warpAffine(ink, cv2.getRotationMatrix2D((iw / 2.0, ih / 2.0), a, 1.0), (iw, ih), flags=cv2.INTER_NEAREST)
        for a in (-4.0, -2.0, 2.0, 4.0)
    ]
    votes = []
    for y in range(0, ih - tile + 1, tile // 2):
        for x in range(0, iw - tile + 1, tile // 2):
            if ink[y : y + tile, x : x + tile].mean() < 8:
                continue
            rs = max(sharp(r[y : y + tile, x : x + tile], 1) for r in rots)
            cs = max(sharp(r[y : y + tile, x : x + tile], 0) for r in rots)
            votes.append(np.log((rs + 1e-9) / (cs + 1e-9)))
    if not votes:
        return 0, 0.0, 0.0
    v = np.asarray(votes)
    return len(votes), float(np.mean(v > 0.3)), float(np.mean(v < -0.3))


def text_direction(img: np.ndarray, tile: int = 160, margin: float = 0.15, prefer: str | None = None) -> str | None:
    """'h' if text lines run horizontally, 'v' if vertically, None if unclear.

    The page is cut into overlapping tiles (at 1000 px); in each tile with ink the projection
    profile across text lines alternates sharply (lines/gaps) while the one along them does not.
    Tiles vote; local tiles work with multi-column layouts and photos better than one global
    profile.
    """
    n, hz, vt = text_votes(img, tile)
    if n < 6:
        return None
    # `prefer`: what the caller's other evidence says (e.g. a clearly landscape outline). Going
    # against it needs a clearer lead (motion blur or rotated ads can tilt a weak vote).
    m_h = margin * (2.3 if prefer == "v" else 1.0)
    m_v = margin * (2.3 if prefer == "h" else 1.0)
    if hz - vt > m_h:
        return "h"
    if vt - hz > m_v:
        return "v"
    return None


def rotate_small_angle(img: np.ndarray, angle: float) -> np.ndarray:
    """Rotate by `angle` degrees (OpenCV convention, positive = counter-clockwise) with white fill."""
    if abs(angle) < 0.05:
        return img
    h, w = img.shape[:2]
    m = cv2.getRotationMatrix2D((w / 2.0, h / 2.0), angle, 1.0)
    fill = 255 if img.ndim == 2 else (255, 255, 255)
    return cv2.warpAffine(img, m, (w, h), flags=cv2.INTER_CUBIC, borderMode=cv2.BORDER_CONSTANT, borderValue=fill)


def rotate_quarter(img: np.ndarray, degrees: int) -> np.ndarray:
    d = int(degrees) % 360
    if d == 90:
        return cv2.rotate(img, cv2.ROTATE_90_CLOCKWISE)
    if d == 180:
        return cv2.rotate(img, cv2.ROTATE_180)
    if d == 270:
        return cv2.rotate(img, cv2.ROTATE_90_COUNTERCLOCKWISE)
    return img


def gutter_profile(gray: np.ndarray, width: int = 800, close: float = 0.006, rows: tuple[float, float] = (0.1, 0.9)) -> np.ndarray:
    """Paper-brightness profile across a landscape spread (one value per column).

    * 90th percentile per column within `rows` (fractions of the height): the paper level,
      mostly ignoring text.
    * 1-D grey closing (~0.6 % of the width): removes printed column rules (1-2 px at this scale,
      dark over the full height); the fold of a book, even pressed flat, is wider.
    * light Gaussian smoothing.
    """
    h, w = gray.shape
    scale = width / float(w)
    small = cv2.resize(gray, (width, max(1, int(h * scale))), interpolation=cv2.INTER_AREA)
    sh = small.shape[0]
    band = small[int(sh * rows[0]) : max(int(sh * rows[0]) + 1, int(sh * rows[1])), :]
    prof = np.percentile(band, 90, axis=0).astype(np.float32).reshape(1, -1)
    k = max(3, int(width * close) | 1)
    prof = cv2.morphologyEx(prof, cv2.MORPH_CLOSE, np.ones((1, k), np.uint8), borderType=cv2.BORDER_REPLICATE)
    prof = cv2.GaussianBlur(prof, (0, 0), sigmaX=width * 0.003, borderType=cv2.BORDER_REPLICATE)
    return prof.ravel()


def find_gutter(
    img: np.ndarray, band: tuple[float, float] = (0.35, 0.65), min_depth: float = 4.0, info: dict | None = None,
    quiet: bool = False,
) -> int:
    """x position of the book fold in a landscape spread.

    `info` (optional) receives "depth" (gray levels) and "clear" (depth >= min_depth).

    Depths are measured in three horizontal bands (top 2-20 %, middle, bottom 80-98 %), each
    max-filtered over +-1 % of the width. Score = 2 x min over bands (near depth) + median (near)
    + median (wide) - center prior: a fold runs through the whole height including the blank
    margins, a column of photos or a printed rule does not.

    The fold is a brightness *valley* in the paper level: brighter paper on both sides. Scored per
    candidate x in the central band:
      depth(x) = min(brightest paper within `win` left, brightest within `win` right) - level(x)
    evaluated with a near window (2.5 %) and a wide one (12 %): a flat-pressed fold is a narrow
    dip (deep in the near window), a curved book a broad shadow (deep in the wide window), while
    photos and dark ads are broad *plateaus* that are only deep in the wide window. The near
    depth counts double. A center prior (an accurate spread outline puts the fold near 50 %) costs
    0.4 gray levels per percent of distance. Too shallow -> split exactly in the middle.
    """
    # brightness = max(B, G, R) (HSV value), not luma: a blue, red or yellow page is as bright as
    # white paper in its own color channel, so the white lettering on a colored page does not
    # make the gaps between letters look like folds; the fold shadow darkens all channels
    gray = img if img.ndim == 2 else cv2.max(cv2.max(img[:, :, 0], img[:, :, 1]), img[:, :, 2])
    w = gray.shape[1]
    # three horizontal bands: the fold runs through the whole height, including the blank top
    # and bottom margins; photos, ads and column rules do not -> median over the bands
    profs = [gutter_profile(gray, 800, rows=r) for r in ((0.02, 0.2), (0.2, 0.8), (0.8, 0.98))]
    n = profs[0].size
    lo, hi = int(n * band[0]), int(n * band[1])

    def depth(prof: np.ndarray, x: int, win: int) -> float:
        left = prof[max(0, x - win) : x]
        right = prof[x + 1 : x + 1 + win]
        if left.size == 0 or right.size == 0:
            return 0.0
        return max(0.0, min(float(left.max()), float(right.max())) - float(prof[x]))

    near, wide = max(3, int(n * 0.025)), int(n * 0.12)
    xs = range(lo, hi + 1)
    # per band and x: near and wide valley depth; then a +-1 % max filter so that a fold that is
    # shifted slightly between bands (a dark column ending at the fold) still lines up
    dn_raw = np.array([[depth(p, x, near) for x in xs] for p in profs], np.float32)
    dw = np.array([[depth(p, x, wide) for x in xs] for p in profs], np.float32)
    k = np.ones((1, max(3, int(n * 0.02) | 1)), np.uint8)
    dn, dw = cv2.dilate(dn_raw, k), cv2.dilate(dw, k)
    # the minimum over the bands counts double: a fold shows in all three, a column of photos or a
    # printed rule is missing in the blank top margin
    score = 2.0 * dn.min(axis=0) + np.median(dn, axis=0) + np.median(dw, axis=0)
    score -= 40.0 * np.abs(np.arange(lo, hi + 1) / n - 0.5)
    i = int(np.argmax(score))
    best_s = float(score[i])
    # the max filter widens the peak (and the center prior then pulls it to the plateau edge):
    # refine within +-1.5 % on the unfiltered near depth summed over the bands
    r = max(2, int(n * 0.015))
    a, b = max(0, i - r), min(dn_raw.shape[1], i + r + 1)
    i = a + int(np.argmax(dn_raw[:, a:b].sum(axis=0)))
    best_x = lo + i
    best_d = float(max(np.median(dn[:, i]), np.median(dw[:, i])))
    if info is not None:
        info.update(depth=best_d, clear=best_d >= min_depth, x=best_x / n)
    if best_d < min_depth:
        if not quiet:
            log(f"spread: no clear fold (depth {best_d:.1f}), splitting at center")
        best_x = n // 2
    elif not quiet:
        log(f"spread: fold at {best_x / n:.3f} (depth {best_d:.1f}, score {best_s:.1f})")
    return int(round(best_x * w / float(n)))


def trim_background(img: np.ndarray, max_trim: float = 0.12) -> np.ndarray:
    """Cut away leftover dark/colored background along the borders (at most max_trim per side)."""
    gray = img if img.ndim == 2 else cv2.cvtColor(img, cv2.COLOR_BGR2GRAY)
    h, w = gray.shape
    scale = min(1.0, 600.0 / max(h, w))
    small = cv2.resize(gray, (max(1, int(w * scale)), max(1, int(h * scale))), interpolation=cv2.INTER_AREA)
    sh, sw = small.shape
    paper = float(np.percentile(small, 90))
    thresh = paper * 0.72
    rows = np.percentile(small, 60, axis=1)
    cols = np.percentile(small, 60, axis=0)

    def first_good(arr, limit):
        for i in range(min(limit, len(arr))):
            if arr[i] >= thresh:
                return i
        return 0

    top = first_good(rows, int(sh * max_trim))
    bottom = first_good(rows[::-1], int(sh * max_trim))
    left = first_good(cols, int(sw * max_trim))
    right = first_good(cols[::-1], int(sw * max_trim))
    if top == bottom == left == right == 0:
        return img
    y0, y1 = int(top / scale), h - int(bottom / scale)
    x0, x1 = int(left / scale), w - int(right / scale)
    if y1 - y0 < h * 0.5 or x1 - x0 < w * 0.5:
        return img
    return img[y0:y1, x0:x1]
