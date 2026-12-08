"""Conservative removal of fingers/thumbs holding the book at the outer page margins.

A blob is treated as a finger only if *all* of these hold (otherwise the page is left alone):

* skin colored: red-yellow but only moderately saturated in Lab (per pixel a* 138-178, chroma
  <= 58; the blob's mean chroma <= 50 and hue 10-50 degrees) - printed red tabs are far more
  saturated, the beige tablecloth or yellowed paper not red enough;
* it touches the outer page edge (the side the book is held from) - a finger comes from outside;
* finger-sized: 0.05 % .. 5 % of the page area, reaching at most 22 % into the page;
* no printed content inside its convex hull: practically no dark pixels (ink, eyes, hair of a
  photographed person, text) - so photos of people and fingers lying on text are not touched.

The blob, grown slightly to include its soft shadow, is filled with the local paper color. Only
skin-colored and neutral (paper/shadow) pixels are replaced; dark ink and colored print inside
the grown area are never overwritten.
"""

from __future__ import annotations

import cv2
import numpy as np

from .log import log

WORK = 1000


def skin_mask(lab_small: np.ndarray) -> np.ndarray:
    """Skin-colored pixels: red-yellow, but only moderately saturated.

    Measured on real shots: fingers have a* 154-165, chroma 29-42, hue 21-36 degrees; the red
    register tabs printed at a phone book's edge have a* 185-199, chroma 65-87. Beige cloth and
    yellowed paper are not red enough (a* ~ 129).
    """
    L = lab_small[:, :, 0].astype(np.int16)
    a = lab_small[:, :, 1].astype(np.int16) - 128
    b = lab_small[:, :, 2].astype(np.int16) - 128
    chroma2 = a * a + b * b
    return ((a >= 10) & (a <= 50) & (b >= 6) & (chroma2 <= 58 * 58) & (L >= 60) & (L <= 245)).astype(np.uint8) * 255


def remove_fingers(page: np.ndarray, edges: tuple[str, ...]) -> tuple[np.ndarray, int]:
    """Remove finger blobs touching the given page edges ('left', 'right', 'top', 'bottom').

    Returns (page, number of blobs removed). Works on a copy; never raises on odd input.
    """
    if page.ndim != 3 or not edges:
        return page, 0
    h, w = page.shape[:2]
    s = min(1.0, WORK / float(max(h, w)))
    small = cv2.resize(page, (max(1, int(w * s)), max(1, int(h * s))), interpolation=cv2.INTER_AREA)
    sh, sw = small.shape[:2]
    lab = cv2.cvtColor(small, cv2.COLOR_BGR2LAB)
    L = lab[:, :, 0].astype(np.float32)
    skin = skin_mask(lab)
    skin = cv2.morphologyEx(skin, cv2.MORPH_OPEN, np.ones((3, 3), np.uint8))
    skin = cv2.morphologyEx(skin, cv2.MORPH_CLOSE, np.ones((5, 5), np.uint8))
    paper = float(np.percentile(L, 90))
    dark = L < paper * 0.45  # ink / eyes / hair / shaded skin
    # printed content: dark and not reddish (a finger's shaded side stays red-yellow; ink is
    # neutral or a print color)
    printed = dark & (lab[:, :, 1] < 136)

    n, labels, stats, _ = cv2.connectedComponentsWithStats(skin, connectivity=8)
    page_area = float(sh * sw)
    touch = max(2, int(0.01 * max(sh, sw)))
    out = page.copy()
    removed = 0
    for i in range(1, n):
        x, y, bw, bh, area = stats[i]
        if not (0.0005 * page_area <= area <= 0.05 * page_area):
            continue
        touches = (
            ("left" in edges and x <= touch)
            or ("right" in edges and x + bw >= sw - touch)
            or ("top" in edges and y <= touch)
            or ("bottom" in edges and y + bh >= sh - touch)
        )
        if not touches:
            continue
        # reach into the page from the touched edge
        if ("left" in edges and x <= touch and x + bw > 0.22 * sw) or (
            "right" in edges and x + bw >= sw - touch and x < 0.78 * sw
        ):
            continue
        blob = (labels == i).astype(np.uint8)
        # the blob as a whole must look like skin, not like a printed red/orange area
        px = lab[blob > 0].astype(np.float32) - np.array([0, 128, 128], np.float32)
        ma, mb = float(px[:, 1].mean()), float(px[:, 2].mean())
        hue = float(np.degrees(np.arctan2(mb, ma)))
        if np.hypot(ma, mb) > 50 or not (10 <= hue <= 50):
            continue
        cnts, _ = cv2.findContours(blob, cv2.RETR_EXTERNAL, cv2.CHAIN_APPROX_SIMPLE)
        hull = np.zeros_like(blob)
        cv2.fillPoly(hull, [cv2.convexHull(np.vstack(cnts))], 1)
        if float(printed[hull > 0].mean()) > 0.003:  # printed content (or a photo's eyes/hair) inside
            continue
        grow = max(3, int(0.012 * max(sh, sw)) | 1)
        fill = cv2.dilate(hull, cv2.getStructuringElement(cv2.MORPH_ELLIPSE, (grow, grow))) > 0
        ring = cv2.dilate(fill.astype(np.uint8), np.ones((grow * 2 + 1, grow * 2 + 1), np.uint8)) > 0
        ring &= ~fill & ~dark & (skin == 0)
        if ring.sum() < 50:
            continue
        color = np.median(small[ring], axis=0)
        # full resolution, inside the bounding box only: replace skin and neutral shadow/paper
        # pixels; keep neutral dark ink and any clearly colored non-skin print (tabs, logos)
        fill_full = cv2.resize(fill.astype(np.uint8), (w, h), interpolation=cv2.INTER_NEAREST) > 0
        hull_full = cv2.resize(hull, (w, h), interpolation=cv2.INTER_NEAREST) > 0
        ys, xs = np.nonzero(fill_full)
        y0, y1, x0, x1 = ys.min(), ys.max() + 1, xs.min(), xs.max() + 1
        roi = out[y0:y1, x0:x1]
        lab_f = cv2.cvtColor(roi, cv2.COLOR_BGR2LAB)
        Lf = lab_f[:, :, 0].astype(np.float32)
        af = lab_f[:, :, 1].astype(np.int16) - 128
        bf = lab_f[:, :, 2].astype(np.int16) - 128
        chroma = np.hypot(af, bf)
        skinlike = (af >= 6) & (bf >= 2) & (chroma <= 60)
        neutral = chroma < 12
        ink = (Lf < paper * 0.45) & ~skinlike
        # inside the hull (verified free of printed content) everything goes, including pink
        # nails and highlights; in the grown shadow rim only skin and neutral pixels
        rim_ok = (skinlike | neutral) & ~ink
        target = hull_full[y0:y1, x0:x1] | (fill_full[y0:y1, x0:x1] & rim_ok)
        target &= ~(ink & neutral)
        roi[target] = color.astype(np.uint8)
        removed += 1
    if removed:
        log(f"fingers: removed {removed} blob(s) at {'/'.join(edges)} edge")
    return out, removed
