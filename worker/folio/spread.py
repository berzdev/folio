"""Book spreads: per-page outline refinement after the fold has been found.

An open book is not one flat rectangle: both pages are tilted and bent differently around the
fold, so a single quadrilateral fitted to the whole spread cuts off an outer edge and leaves the
pages skewed. After the fold is known, each page is detected again in the raw image, restricted
to its side of the fold line, and perspective-corrected on its own. If that result is not
plausible, the caller falls back to the plain half of the warped spread.
"""

from __future__ import annotations

import cv2
import numpy as np

from . import detect, geometry
from .log import log


def _apply(m: np.ndarray, pts: np.ndarray) -> np.ndarray:
    return cv2.perspectiveTransform(np.asarray(pts, np.float64).reshape(-1, 1, 2), m).reshape(-1, 2)


def refine_page(
    img: np.ndarray,
    t_raw_to_spread: np.ndarray,
    spread_size: tuple[int, int],
    gx: int,
    side: str,
) -> np.ndarray | None:
    """Return the page on `side` warped on its own quad, oriented like the spread, or None."""
    sw, sh = spread_size
    h, w = img.shape[:2]
    inv = np.linalg.inv(t_raw_to_spread)
    if side == "left":
        half = np.array([[0, 0], [gx, 0], [gx, sh - 1], [0, sh - 1]], np.float64)
    else:
        half = np.array([[gx, 0], [sw - 1, 0], [sw - 1, sh - 1], [gx, sh - 1]], np.float64)
    half_raw = _apply(inv, half)
    fold_raw = _apply(inv, np.array([[gx, 0], [gx, sh - 1]], np.float64))

    # search region (built at working resolution): the half, grown by 6 % of the frame (pages
    # often stick out of the spread quad), but never across the fold line
    sc = detect.WORK_WIDTH / float(w)
    mw_, mh_ = detect.WORK_WIDTH, max(1, int(round(h * sc)))
    hs, fs = half_raw * sc, fold_raw * sc
    mask = np.zeros((mh_, mw_), np.uint8)
    cv2.fillConvexPoly(mask, hs.astype(np.int32), 255)
    grow = int(max(mh_, mw_) * 0.06) | 1
    mask = cv2.dilate(mask, cv2.getStructuringElement(cv2.MORPH_ELLIPSE, (grow, grow)))
    (x0, y0), (x1, y1) = fs
    yy, xx = np.mgrid[0:mh_, 0:mw_]
    cross = (x1 - x0) * (yy - y0) - (y1 - y0) * (xx - x0)
    c = hs.mean(axis=0)
    side_sign = np.sign((x1 - x0) * (c[1] - y0) - (y1 - y0) * (c[0] - x0))
    mask[np.sign(cross) != side_sign] = 0

    d = detect.detect_page(img, roi=mask, quiet=True)
    if d.method == "full-frame":
        log(f"spread: {side} page outline not found, using half of spread")
        return None
    q_raw = d.corners * np.array([w - 1, h - 1])
    q_sp = _apply(t_raw_to_spread, q_raw)

    # plausibility: similar area as the half, centroid on the right side of the fold
    a_half = abs(cv2.contourArea(half.astype(np.float32)))
    a_q = abs(cv2.contourArea(q_sp.astype(np.float32)))
    cx = q_sp[:, 0].mean()
    if not (0.75 <= a_q / max(a_half, 1.0) <= 1.5) or (side == "left") != (cx < gx):
        log(f"spread: {side} page outline implausible (area x{a_q / max(a_half, 1):.2f}), using half of spread")
        return None

    # a page is a rectangle seen almost head-on: opposite edges of its outline in the spread
    # frame must be nearly parallel. A crooked trapezoid means the mask stopped at colored print
    # (e.g. a red tab at the top edge) - then the plain half is safer.
    o = detect.order_corners(q_sp)

    def ang(a, b):
        return np.degrees(np.arctan2(b[1] - a[1], b[0] - a[0]))

    top, bottom = ang(o[0], o[1]), ang(o[3], o[2])
    left, right = ang(o[0], o[3]), ang(o[1], o[2])
    skew = max(abs((top - bottom + 180) % 360 - 180), abs((left - right + 180) % 360 - 180))
    if skew > 3.0:
        log(f"spread: {side} page outline not rectangular ({skew:.1f} deg), using half of spread")
        return None

    # order the corners as they appear in the spread frame, so the page comes out upright, and
    # add a 1.5 % safety margin on the three outer sides (the paper mask tends to stop a few
    # pixels inside the real edge where colored print reaches the border); the fold side stays
    tl, tr, br, bl = detect.order_corners(q_sp)
    pw_ = max(np.linalg.norm(tr - tl), np.linalg.norm(br - bl))
    ph_ = max(np.linalg.norm(bl - tl), np.linalg.norm(br - tr))
    mx, my = 0.015 * pw_, 0.015 * ph_
    tl = tl + [-mx if side == "left" else 0, -my]
    bl = bl + [-mx if side == "left" else 0, my]
    tr = tr + [mx if side == "right" else 0, -my]
    br = br + [mx if side == "right" else 0, my]
    q_raw2 = _apply(inv, np.array([tl, tr, br, bl]))
    corners = np.clip(q_raw2 / np.array([w - 1, h - 1]), 0.0, 1.0)
    page = geometry.warp(img, corners)
    log(f"spread: {side} page refined on its own outline ({d.method})")
    return page
