"""Page outline detection.

Works on a downscaled copy and returns four corners normalized to 0..1 in the input image.
Independent candidate generators are scored against each other, so detection works both
on the dark CZUR mat (bright page, dark background) and on a light desk (page is whiter and
less saturated than the desk, edges are visible):

* "paper": a whiteness map (bright and unsaturated), Otsu-thresholded and morphologically
  closed so text does not punch holes into the page.
* "foreground": everything far from the background colors learned in the border band of the
  frame (background_distance), closed; "foreground-cut" additionally opened with a 41 px
  ellipse, which cuts hands off the page at the narrow wrist/finger bridge.
* "edges": Canny edges, dilated, closed contours.

Each candidate contour becomes a quadrilateral (polygon approximation of its convex hull,
falling back to the minimum-area rectangle) and is scored by area, rectangularity and how
much whiter the inside is than a ring around it.
"""

from __future__ import annotations

import hashlib
import os
from dataclasses import dataclass

import cv2
import numpy as np

from .log import log

WORK_WIDTH = 1000
# FOLIO_DEBUG=1: log the border colors and every outline candidate with its score
_DEBUG = bool(os.environ.get("FOLIO_DEBUG"))
# background model of the last frame (a spread runs detection three times on the same raw)
_bg_cache: dict = {}


@dataclass
class Detection:
    corners: np.ndarray  # (4,2) float, normalized 0..1, TL TR BR BL
    method: str
    score: float


def order_corners(pts: np.ndarray) -> np.ndarray:
    """Order 4 points as top-left, top-right, bottom-right, bottom-left."""
    pts = np.asarray(pts, dtype=np.float64).reshape(4, 2)
    c = pts.mean(axis=0)
    ang = np.arctan2(pts[:, 1] - c[1], pts[:, 0] - c[0])
    pts = pts[np.argsort(ang)]  # clockwise in image coords, starting near -pi (left)
    # rotate so the first point is the one with the smallest x+y (top-left)
    k = int(np.argmin(pts.sum(axis=1)))
    pts = np.roll(pts, -k, axis=0)
    return pts


def full_frame() -> np.ndarray:
    return np.array([[0, 0], [1, 0], [1, 1], [0, 1]], dtype=np.float64)


def _quad_from_contour(cnt: np.ndarray) -> np.ndarray | None:
    hull = cv2.convexHull(cnt)
    peri = cv2.arcLength(hull, True)
    if peri <= 0:
        return None
    for eps in (0.01, 0.015, 0.02, 0.03, 0.04, 0.05, 0.07):
        approx = cv2.approxPolyDP(hull, eps * peri, True)
        if len(approx) == 4:
            return approx.reshape(4, 2).astype(np.float64)
    box = cv2.boxPoints(cv2.minAreaRect(hull))
    return box.astype(np.float64)


def _whiteness(small_bgr: np.ndarray, k: float = 2.0) -> np.ndarray:
    """Bright *and* unsaturated = paper. Desks, wood and mats are darker or more colorful."""
    hsv = cv2.cvtColor(small_bgr, cv2.COLOR_BGR2HSV).astype(np.float32)
    w = hsv[:, :, 2] - k * hsv[:, :, 1]
    return np.clip(w, 0, 255).astype(np.uint8)


def background_distance(small_bgr: np.ndarray) -> np.ndarray | None:
    """Lab distance (float32, h x w) of each pixel to the nearest background color, or None.

    The border band (3 % of the width) is clustered into 8 Lab colors: desk, cloth pattern, floor,
    the user's hands holding the book. Paper must not end up in this model when the book touches
    the frame edge, or the page itself counts as background: bright neutral border pixels are left
    out, and so is every cluster that also covers part of the middle of the frame (where the book
    lies) and looks like paper (see is_paper). Returns None if the border is mostly paper (the
    page fills the frame; nothing to learn from).
    """
    lab = cv2.cvtColor(cv2.GaussianBlur(small_bgr, (5, 5), 0), cv2.COLOR_BGR2LAB).astype(np.float32)
    h, w = lab.shape[:2]
    b = max(4, int(w * 0.03))
    # border segment of each pixel: 10 per side
    seg = np.zeros((h, w), np.int16)
    seg[:, :] = (np.arange(w) * 10 // w)[None, :]
    sides = (lab[:b], lab[-b:], lab[:, :b], lab[:, -b:])
    segs = (seg[:b], seg[-b:] + 10, (np.arange(h) * 10 // h)[:, None].repeat(b, 1) + 20,
            (np.arange(h) * 10 // h)[:, None].repeat(b, 1) + 30)
    border = np.concatenate([x.reshape(-1, 3) for x in sides])[::3]
    bseg = np.concatenate([x.reshape(-1) for x in segs])[::3]
    chroma = np.hypot(border[:, 1] - 128, border[:, 2] - 128)
    paperlike = (border[:, 0] > 170) & (chroma < 10)
    if paperlike.mean() > 0.5:
        return None
    bg = np.ascontiguousarray(border[~paperlike])
    bseg = bseg[~paperlike]
    if len(bg) < 64:
        return None
    crit = (cv2.TERM_CRITERIA_EPS + cv2.TERM_CRITERIA_MAX_ITER, 20, 1.0)
    cv2.setRNGSeed(1)
    _, labels, centers = cv2.kmeans(bg, 8, None, crit, 2, cv2.KMEANS_PP_CENTERS)
    labels = labels.ravel()
    seg_total = np.maximum(np.bincount(bseg, minlength=40), 1)
    mid = lab[int(h * 0.375) : int(h * 0.625), int(w * 0.375) : int(w * 0.625)].reshape(-1, 3)[::3]
    wt = np.array([0.5, 1.0, 1.0], np.float32)

    def is_paper(i: int) -> bool:
        """Paper clusters also cover > 10 % of the middle of the frame and are clearly colored
        (yellow, pink, blue, red pages), light, or concentrated in a few border segments (where
        the book touches the edge). Measured: paper clusters L 172-209 or chroma 21-89; cloth
        clusters L 120-166, chroma <= 14, spread over 15-42 % of the segments, also match 10-35 %
        of the middle (gray text/paper mixtures) and must stay; hands had chroma 15-23."""
        c = centers[i]
        chroma_c = float(np.hypot(c[1] - 128, c[2] - 128))
        light = c[0] >= 170 and abs(c[1] - 128) <= 6  # white or yellowish paper, not reddish skin
        share_w = float(np.mean(np.linalg.norm((mid - c) * wt, axis=1) < 20))
        if (chroma_c >= 30 or (light and chroma_c < 18)) and share_w >= 0.10:
            return True  # strongly colored or light paper, darker at the frame edge (lightness counts half)
        if chroma_c >= 45 and share_w >= 0.03:
            return True  # saturated print (red cover, yellow tabs): cloth, wood, skin are never this colorful
        spread = float(np.mean(np.bincount(bseg[labels == i], minlength=40) / seg_total >= 0.2))
        if not (chroma_c >= 18 or (light and chroma_c < 30) or (c[0] >= 160 and c[2] <= 130 and spread <= 0.15)):
            return False
        return float(np.mean(np.linalg.norm(mid - c, axis=1) < 22)) > 0.10

    paper = [i for i in range(len(centers)) if is_paper(i)]
    if _DEBUG:
        log(f"  border colors {np.round(centers).astype(int).tolist()}, paper {paper}")
    if paper:
        log(f"detect: {len(paper)} border color(s) also fill the middle (paper), not background")
    keep = [c for i, c in enumerate(centers) if i not in paper]
    if not keep:
        return None
    flat = lab.reshape(-1, 3)
    d = np.full(flat.shape[0], np.inf, np.float32)
    for c in keep:
        d = np.minimum(d, np.sum((flat - c) ** 2, axis=1))
    return np.sqrt(d).reshape(h, w)


def foreground_mask(small_bgr: np.ndarray) -> np.ndarray | None:
    """Pixels far (dE > 22) from all background colors (uint8 0/255), see background_distance."""
    d = background_distance(small_bgr)
    if d is None:
        return None
    return ((d > 22) * 255).astype(np.uint8)


def _score(quad: np.ndarray, white: np.ndarray, cnt: np.ndarray) -> float:
    h, w = white.shape
    img_area = float(h * w)
    qarea = abs(cv2.contourArea(quad.astype(np.float32)))
    frac = qarea / img_area
    if frac < 0.08 or frac > 0.995:
        return -1.0
    if not cv2.isContourConvex(quad.astype(np.int32).reshape(-1, 1, 2)):
        return -1.0
    # angles should be roughly right angles
    cos_max = 0.0
    for i in range(4):
        a, b, c = quad[i - 1], quad[i], quad[(i + 1) % 4]
        v1, v2 = a - b, c - b
        cos = abs(np.dot(v1, v2) / (np.linalg.norm(v1) * np.linalg.norm(v2) + 1e-9))
        cos_max = max(cos_max, cos)
    if cos_max > 0.5:  # worse than ~60 degrees
        return -1.0
    # how well the quad describes its blob: IoU (symmetric; a quad much smaller or larger than
    # the blob - e.g. a blob merged with the user's hands - scores low)
    mask = np.zeros_like(white)
    cv2.fillConvexPoly(mask, quad.astype(np.int32), 255)
    blob = np.zeros_like(white)
    cv2.drawContours(blob, [cnt], -1, 255, -1)
    inter = float(np.count_nonzero(mask & blob))
    union = float(np.count_nonzero(mask | blob))
    rect = inter / union if union else 0.0
    ring = cv2.dilate(mask, np.ones((25, 25), np.uint8)) & ~mask
    inside = float(white[mask > 0].mean()) if (mask > 0).any() else 0.0
    outside = float(white[ring > 0].mean()) if (ring > 0).any() else inside
    contrast = max(0.0, inside - outside) / 255.0
    # a real sheet fills its quadrilateral almost completely; edge blobs that merge with cables or
    # desk clutter do not -> penalize poor fill strongly; prefer bigger and more contrasted outlines
    return frac * 0.5 + rect**3 * 1.2 + contrast * 1.5 + (1 - cos_max) * 0.3


def detect_page(img: np.ndarray, roi: np.ndarray | None = None, quiet: bool = False) -> Detection:
    """Detect the page (or book spread) outline. Falls back to the full frame.

    roi: optional uint8 mask (any size, nonzero = search here), used to find one page of a spread
    on its side of the fold.
    """
    h, w = img.shape[:2]
    scale = min(1.0, WORK_WIDTH / float(w))  # never upscale (tiny or very thin inputs)
    small = cv2.resize(img, (max(1, int(round(w * scale))), max(1, int(round(h * scale)))), interpolation=cv2.INTER_AREA)
    sh, sw = small.shape[:2]
    roi_s = None
    if roi is not None:
        roi_s = cv2.resize(roi, (sw, sh), interpolation=cv2.INTER_NEAREST) > 0
        if roi_s.sum() < sw * sh * 0.02:
            roi_s = None
    white = _whiteness(small)
    try:
        # the background model depends only on the frame: computed once per image (the per-page
        # refinement of a spread calls this again with a search region)
        key = hashlib.blake2b(small.tobytes(), digest_size=16).digest()
        if _bg_cache.get("key") != key:
            _bg_cache.clear()
            _bg_cache.update(key=key, d=background_distance(small))
        bgd = _bg_cache["d"]
    except cv2.error as e:  # pragma: no cover
        log(f"detect: background model failed: {e}")
        bgd = None
    if bgd is not None:
        # the contrast term of the score: "paper" is white *or* clearly not background, so
        # yellow, pink and blue pages (and a white page next to them) count as well
        white = np.maximum(white, np.clip((bgd - 12.0) * (255.0 / 25.0), 0, 255).astype(np.uint8))
    if roi_s is not None:
        white = np.where(roi_s, white, 0).astype(np.uint8)
    candidates: list[tuple[np.ndarray, np.ndarray, str]] = []

    # --- paper: whiteness threshold, several saturation weights (colored page content vs. colored desk)
    for k in (1.2, 2.0, 3.0):
        try:
            wk = _whiteness(small, k)
            blur = cv2.GaussianBlur(wk, (5, 5), 0)
            if roi_s is not None:  # Otsu on the region only, then cut everything outside
                tv, _ = cv2.threshold(blur[roi_s].reshape(-1, 1), 0, 255, cv2.THRESH_BINARY + cv2.THRESH_OTSU)
                th = np.where(roi_s & (blur > tv), 255, 0).astype(np.uint8)
            else:
                _, th = cv2.threshold(blur, 0, 255, cv2.THRESH_BINARY + cv2.THRESH_OTSU)
            th = cv2.morphologyEx(th, cv2.MORPH_CLOSE, cv2.getStructuringElement(cv2.MORPH_RECT, (15, 15)))
            th = cv2.morphologyEx(th, cv2.MORPH_OPEN, cv2.getStructuringElement(cv2.MORPH_RECT, (31, 31)))
            cnts, _ = cv2.findContours(th, cv2.RETR_EXTERNAL, cv2.CHAIN_APPROX_SIMPLE)
            for c in sorted(cnts, key=cv2.contourArea, reverse=True)[:3]:
                q = _quad_from_contour(c)
                if q is not None:
                    candidates.append((q, c, f"paper(k={k})"))
        except cv2.error as e:  # pragma: no cover
            log(f"detect: paper candidate failed: {e}")

    # --- foreground: everything that does not look like the border (desk, floor, hands)
    try:
        fg = None if bgd is None else ((bgd > 22) * 255).astype(np.uint8)
        if fg is not None:
            if roi_s is not None:
                fg[~roi_s] = 0
            # small closing for clean pages; large closing for pages whose color is close to the
            # background (salmon-colored pages next to hands and a beige cloth) so the mask has gaps
            for ck in (21, 45):
                m = cv2.morphologyEx(fg, cv2.MORPH_CLOSE, cv2.getStructuringElement(cv2.MORPH_RECT, (ck, ck)))
                m = cv2.morphologyEx(m, cv2.MORPH_OPEN, cv2.getStructuringElement(cv2.MORPH_RECT, (25, 25)))
                # also with a hard opening: fingers lying on the page margin are the only bridge
                # between the page and the hand beside it; cut there, the hand falls off
                m_cut = cv2.morphologyEx(m, cv2.MORPH_OPEN, cv2.getStructuringElement(cv2.MORPH_ELLIPSE, (41, 41)))
                for mm, tag in ((m, "foreground"), (m_cut, "foreground-cut")):
                    cnts, _ = cv2.findContours(mm, cv2.RETR_EXTERNAL, cv2.CHAIN_APPROX_SIMPLE)
                    for c in sorted(cnts, key=cv2.contourArea, reverse=True)[:2]:
                        q = _quad_from_contour(c)
                        if q is not None:
                            candidates.append((q, c, tag))
    except cv2.error as e:  # pragma: no cover
        log(f"detect: foreground candidate failed: {e}")

    # --- edges
    try:
        gray = cv2.cvtColor(small, cv2.COLOR_BGR2GRAY)
        gray = cv2.GaussianBlur(gray, (5, 5), 0)
        med = float(np.median(gray))
        edges = cv2.Canny(gray, int(max(0, 0.66 * med)), int(min(255, 1.33 * med)))
        edges = cv2.dilate(edges, np.ones((5, 5), np.uint8))
        edges = cv2.morphologyEx(edges, cv2.MORPH_CLOSE, np.ones((9, 9), np.uint8))
        if roi_s is not None:
            edges[~roi_s] = 0
        cnts, _ = cv2.findContours(edges, cv2.RETR_LIST, cv2.CHAIN_APPROX_SIMPLE)
        for c in sorted(cnts, key=cv2.contourArea, reverse=True)[:8]:
            q = _quad_from_contour(c)
            if q is not None:
                candidates.append((q, c, "edges"))
    except cv2.error as e:  # pragma: no cover
        log(f"detect: edge candidate failed: {e}")

    best: tuple[float, np.ndarray, str] | None = None
    for q, cnt, method in candidates:
        q = np.clip(q, [0, 0], [sw - 1, sh - 1])
        s = _score(q, white, cnt)
        if method == "edges" and s > 0:
            s *= 0.9  # edge contours merge with any clutter: only a fallback, must be clearly better
        if _DEBUG and s > 0:
            log(f"  cand {method} {s:.2f} area {abs(cv2.contourArea(q.astype(np.float32))) / (sw * sh):.2f} {np.round(q).astype(int).tolist()}")
        if s > 0 and (best is None or s > best[0]):
            best = (s, q, method)

    if best is None:
        if not quiet:
            log("detect: no page outline found, using full frame")
        return Detection(full_frame(), "full-frame", 0.0)

    s, q, method = best
    norm = order_corners(q) / np.array([sw - 1, sh - 1], dtype=np.float64)
    norm = np.clip(norm, 0.0, 1.0)
    if not quiet:
        log(f"detect: {method} outline, score {s:.2f}")
    return Detection(norm, method, s)


def fragment_of_larger_object(img: np.ndarray, corners: np.ndarray) -> str | None:
    """Explain why `corners` look like a fragment of a larger foreground object, or None.

    True fragment: the outline covers < 30 % of the frame, and the foreground (see
    foreground_mask) outside it is > 8 % of the frame and > 60 % of the outline's own area.
    Measured: a fragment on a real shot 0.16 outside vs 0.17 inside; good spread outlines ~0.01
    outside; a small booklet alone on a desk 0.05 outside vs 0.09 inside (kept).
    """
    h, w = img.shape[:2]
    s = min(1.0, WORK_WIDTH / float(w))
    small = cv2.resize(img, (max(1, int(round(w * s))), max(1, int(round(h * s)))), interpolation=cv2.INTER_AREA)
    sh, sw = small.shape[:2]
    inside = np.zeros((sh, sw), np.uint8)
    cv2.fillConvexPoly(inside, (np.asarray(corners) * [sw - 1, sh - 1]).astype(np.int32), 1)
    frac = float(inside.mean())
    if frac >= 0.30:
        return None
    fg = foreground_mask(small)
    if fg is None:
        return None
    fg = cv2.morphologyEx(fg, cv2.MORPH_OPEN, np.ones((9, 9), np.uint8))
    outside = float(np.count_nonzero(fg[inside == 0])) / fg.size
    if outside > 0.08 and outside > 0.6 * frac:
        return f"covers {frac:.0%}, foreground outside {outside:.0%}"
    return None
