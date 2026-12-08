"""The `process` command: raw camera shot -> one or two finished pages."""

from __future__ import annotations

import os
from typing import Any

import cv2
import numpy as np

from . import DEFAULT_DPI, detect, enhance, fingers, geometry, imgio, spread
from .log import log

DEFAULT_PROFILE = {"color": "color", "layout": "single", "crop": True, "deskew": True, "flatfield": True}
COLORS = ("color", "gray", "bw", "original")
LAYOUTS = ("single", "spread")


def normalize_profile(p: dict | None) -> dict:
    prof = dict(DEFAULT_PROFILE)
    if p:
        prof.update({k: v for k, v in p.items() if k in DEFAULT_PROFILE})
    if prof["color"] not in COLORS:
        log(f"unknown color mode {prof['color']!r}, using 'color'")
        prof["color"] = "color"
    if prof["layout"] not in LAYOUTS:
        log(f"unknown layout {prof['layout']!r}, using 'single'")
        prof["layout"] = "single"
    for k in ("crop", "deskew", "flatfield"):
        prof[k] = bool(prof[k])
    return prof


def sharpness_map(img: np.ndarray) -> np.ndarray:
    """Laplacian of the grayscale raw at half resolution (float32)."""
    g = cv2.cvtColor(img, cv2.COLOR_BGR2GRAY) if img.ndim == 3 else img
    half = cv2.resize(g, (g.shape[1] // 2, g.shape[0] // 2), interpolation=cv2.INTER_AREA)
    return cv2.Laplacian(half, cv2.CV_32F)


def sharpness(lap: np.ndarray, poly_raw: np.ndarray | None) -> float:
    """Variance of the Laplacian inside a raw-pixel polygon (whole frame if None)."""
    if poly_raw is None:
        return round(float(lap.var()), 1)
    mask = np.zeros(lap.shape, np.uint8)
    cv2.fillPoly(mask, [np.round(np.asarray(poly_raw) / 2.0).astype(np.int32)], 1)
    if mask.sum() < 1000:
        return round(float(lap.var()), 1)
    return round(float(lap[mask > 0].var()), 1)


def blur(gray: np.ndarray, poly_raw: np.ndarray | None, tile: int = 128) -> float | None:
    """How blurry a page is, 0 (sharp) .. 1 (very blurry); None if the page has no structure to judge.

    Content-independent (unlike `sharpness`, which mostly counts ink): in tiles with some contrast,
    compare the second derivative at 1/2 resolution with the one at 1/8 resolution. A sharp edge
    keeps most of its curvature at the fine scale, a defocused one loses it, whatever the edge
    density, font size or halftone. The mean of the best 10 % of the tiles is used: a sharp page
    has at least some crisp text, while photos and soft print on it do not count against it.
    Measured on the central 70 % of the page's bounding box in the raw (no resampling).
    """
    h, w = gray.shape[:2]
    if poly_raw is None:
        x0, y0, x1, y1 = 0.0, 0.0, float(w), float(h)
    else:
        p = np.asarray(poly_raw, np.float64).reshape(-1, 2)
        (x0, y0), (x1, y1) = p.min(0), p.max(0)
    dx, dy = (x1 - x0) * 0.15, (y1 - y0) * 0.15
    x0, x1 = int(max(0, x0 + dx)), int(min(w, x1 - dx))
    y0, y1 = int(max(0, y0 + dy)), int(min(h, y1 - dy))
    ny, nx = (y1 - y0) // tile, (x1 - x0) // tile
    if nx < 1 or ny < 1:
        return None
    g = gray[y0:y0 + ny * tile, x0:x0 + nx * tile]

    def band(f: int):
        s = cv2.resize(g, (nx * tile // f, ny * tile // f), interpolation=cv2.INTER_AREA).astype(np.float32)
        t = tile // f
        ex = np.abs(cv2.Sobel(s, cv2.CV_32F, 2, 0, ksize=3)).reshape(ny, t, nx, t).mean(axis=(1, 3)) * f
        ey = np.abs(cv2.Sobel(s, cv2.CV_32F, 0, 2, ksize=3)).reshape(ny, t, nx, t).mean(axis=(1, 3)) * f
        return s, ex, ey

    _, fx, fy = band(2)
    s8, cx, cy = band(8)
    t = tile // 8
    k = np.ones((3, 3), np.uint8)
    rng = (cv2.dilate(s8, k) - cv2.erode(s8, k)).reshape(ny, t, nx, t).max(axis=(1, 3))
    # tiles with real ink: at least half the contrast of the strongest tiles (show-through and
    # shading on a near-blank page are soft by nature and must not count)
    ok = (rng >= max(60.0, 0.5 * float(np.percentile(rng, 98)))) & (cx > 0) & (cy > 0)
    if ok.sum() < 4:
        return None
    ratio = np.minimum(fx[ok] / cx[ok], fy[ok] / cy[ok])
    k = max(3, ratio.size // 10)
    v = float(np.sort(ratio)[-k:].mean())
    # observed: clearly defocused pages 0.08-0.10, sharp pages 0.10-0.43 (median 0.24)
    return round(float(np.clip((0.22 - v) / 0.13, 0.0, 1.0)), 3)


def _safe_blur(gray: np.ndarray | None, poly_raw: np.ndarray | None) -> float | None:
    if gray is None:
        return None
    try:
        return blur(gray, poly_raw)
    except Exception as e:  # pragma: no cover
        log(f"blur measure failed ({e})")
        return None


def _spread_hint(page: np.ndarray) -> str | None:
    """'spread' if a page found in single mode is clearly two pages: a landscape outline of two
    portrait pages (aspect >= 1.3) with horizontal text and a deep fold near the middle."""
    ph, pw = page.shape[:2]
    if pw < 1.3 * ph:
        return None
    try:
        fold: dict = {}
        geometry.find_gutter(page, band=(0.4, 0.6), info=fold, quiet=True)
        if fold.get("depth", 0.0) < 8.0:
            return None
        if geometry.text_direction(page, prefer="h") != "h":
            return None
    except Exception as e:  # pragma: no cover
        log(f"layout hint failed ({e})")
        return None
    return "spread"


def _finish(
    page: np.ndarray, prof: dict, rotation: int, dpi: int, out_dir: str, name: str, finger_edges: tuple[str, ...] = (),
    written: list[str] | None = None,
) -> dict[str, Any]:
    """Finger removal, deskew, tone, rotate, save. Returns the page JSON (without side/corners).

    Paths of files about to be written are appended to `written` (for cleanup on failure).
    """
    written = [] if written is None else written
    if finger_edges and prof["crop"] and prof["color"] != "original":
        try:
            page, _ = fingers.remove_fingers(page, finger_edges)
        except Exception as e:  # never fail a page because of this
            log(f"{name}: finger removal failed ({e}), skipped")
    if prof["deskew"]:
        try:
            angle = geometry.estimate_skew(page)
            if angle:
                log(f"{name}: deskew {angle:+.2f} deg")
                page = geometry.rotate_small_angle(page, angle)
        except Exception as e:  # never fail a page because of deskew
            log(f"{name}: deskew failed ({e}), skipped")

    mode = prof["color"]
    try:
        if mode == "color":
            out = enhance.color_page(page)
        elif mode == "gray":
            out = enhance.gray_page(page)
        elif mode == "bw":
            out = enhance.bw_page(page, dpi)
        else:
            out = page
    except Exception as e:
        log(f"{name}: tone processing '{mode}' failed ({e}), saving unprocessed")
        out, mode = page, "original"

    if rotation:
        out = geometry.rotate_quarter(out, rotation)

    if mode == "bw":
        image = os.path.join(out_dir, f"{name}.png")
        written.append(image)
        imgio.save_bilevel_png(image, out, dpi)
        thumb_src = out.astype(np.uint8) * 255
    else:
        image = os.path.join(out_dir, f"{name}.jpg")
        written.append(image)
        imgio.save_jpeg(image, out, dpi)
        thumb_src = out
    thumb = os.path.join(out_dir, f"{name}.thumb.jpg")
    written.append(thumb)
    imgio.save_thumb(thumb, thumb_src if thumb_src.ndim == 3 else cv2.cvtColor(thumb_src, cv2.COLOR_GRAY2BGR))
    h, w = out.shape[:2]
    return {"image": os.path.abspath(image), "thumb": os.path.abspath(thumb), "width": int(w), "height": int(h)}


def process(*args, **kwargs) -> dict[str, Any]:
    """Process one raw shot (see _process). On failure, removes the files this call wrote, e.g.
    the left page of a spread when the right one failed."""
    written: list[str] = []
    try:
        return _process(*args, written=written, **kwargs)
    except BaseException:
        for f in written:
            try:
                os.unlink(f)
            except OSError:
                pass
        raise


def _process(
    input_path: str,
    output_dir: str,
    name: str,
    profile: dict | None = None,
    flatfield_path: str | None = None,
    corners: list | None = None,
    side: str | None = None,
    rotation: int = 0,
    dpi: int = DEFAULT_DPI,
    written: list[str] | None = None,
) -> dict[str, Any]:
    prof = normalize_profile(profile)
    os.makedirs(output_dir, exist_ok=True)
    rotation = int(rotation) % 360
    if rotation not in (0, 90, 180, 270):
        log(f"rotation {rotation} is not a multiple of 90, ignored")
        rotation = 0
    if side not in (None, "left", "right"):
        raise ValueError(f"invalid side {side!r}")

    img = imgio.load(input_path)
    log(f"loaded {input_path} {img.shape[1]}x{img.shape[0]}, profile {prof}")

    if prof["flatfield"] and flatfield_path:
        try:
            calib = imgio.load(flatfield_path)
            if calib.shape[:2] != img.shape[:2]:
                calib = cv2.resize(calib, (img.shape[1], img.shape[0]), interpolation=cv2.INTER_AREA)
            img = enhance.flatfield(img, calib)
            log("flat-field applied")
        except Exception as e:
            log(f"flat-field failed ({e}), skipped")

    # --- outline
    if corners is not None:
        try:
            c = np.asarray(corners, dtype=np.float64).reshape(4, 2)
            c = np.clip(c, 0.0, 1.0)
        except Exception as e:
            log(f"invalid --corners ({e}), using full frame")
            c = detect.full_frame()
        method = "manual"
    elif prof["crop"]:
        try:
            d = detect.detect_page(img)
            c, method = d.corners, d.method
            if prof["layout"] == "spread" and method != "full-frame":
                frag = detect.fragment_of_larger_object(img, c)
                if frag:
                    # the outline is one ad box / page fragment of a bigger book (pages whose color
                    # is close to the background): splitting it would give two sideways fragments,
                    # the full frame at least gives both complete pages (with some background)
                    log(f"spread: outline is a fragment ({frag}), using full frame")
                    c, method = detect.full_frame(), "full-frame"
        except Exception as e:
            log(f"detection failed ({e}), using full frame")
            c, method = detect.full_frame(), "full-frame"
    else:
        c, method = detect.full_frame(), "full-frame"

    try:
        page, m_raw = geometry.warp_m(img, c)
    except Exception as e:
        log(f"warp failed ({e}), using full frame")
        page, c, m_raw = img, detect.full_frame(), np.eye(3)
    corners_out = [[round(float(x), 5), round(float(y), 5)] for x, y in c]
    try:
        lap = sharpness_map(img)
        gray = cv2.cvtColor(img, cv2.COLOR_BGR2GRAY) if img.ndim == 3 else img
    except Exception as e:  # pragma: no cover
        log(f"sharpness failed ({e})")
        lap = gray = None
    raw_wh = np.array([img.shape[1] - 1, img.shape[0] - 1], np.float64)

    results = []
    layout_hint = None
    if prof["layout"] == "spread":
        ph, pw = page.shape[:2]
        # the fold runs across the text lines: if text runs vertically the book lies rotated by
        # 90 degrees. Text direction decides; the outline's aspect ratio only if text is unclear.
        try:
            aspect = pw / float(ph)
            prefer = "h" if aspect > 1.15 else ("v" if aspect < 1 / 1.15 else None)
            tdir = geometry.text_direction(page, prefer=prefer)
            if tdir == "v" and prefer == "h":
                # a clearly landscape outline is two portrait pages side by side; one page with
                # vertical text (an ad, a page of narrow index columns) must not turn the whole
                # spread: only if *both* halves read vertically on their own
                halves_v = [geometry.text_direction(page[:, :pw // 2], prefer="h"),
                            geometry.text_direction(page[:, pw // 2:], prefer="h")]
                if halves_v != ["v", "v"]:
                    log(f"spread: text reads vertically, but not on both pages ({halves_v}), keeping landscape")
                    tdir = None
        except Exception as e:
            log(f"spread: text direction failed ({e})")
            tdir = None
        turn = tdir == "v" if tdir else ph > pw
        log(f"spread: text direction {tdir or 'unclear'}, outline {'portrait' if ph > pw else 'landscape'}"
            f"{', rotating by 90 degrees' if turn else ''}")
        if turn:
            page = cv2.rotate(page, cv2.ROTATE_90_COUNTERCLOCKWISE)
            # (x, y) -> (y, pw - 1 - x)
            m_raw = np.array([[0, 1, 0], [-1, 0, pw - 1], [0, 0, 1]], np.float64) @ m_raw
        fold: dict = {}
        try:
            gx = geometry.find_gutter(page, info=fold)
        except Exception as e:
            log(f"spread: gutter search failed ({e}), splitting at center")
            gx = page.shape[1] // 2
        # a spread is landscape once its text is upright; an upright portrait outline without a
        # fold is one page (e.g. a cover) shot in spread mode
        if page.shape[0] > 1.15 * page.shape[1] and fold.get("clear") is False and method != "manual":
            layout_hint = "single"
        halves = {"left": page[:, :gx], "right": page[:, gx:]}
        wanted = [side] if side else ["left", "right"]
        for s in wanted:
            half = None
            if prof["crop"] and method != "manual":
                try:
                    half = spread.refine_page(img, m_raw, (page.shape[1], page.shape[0]), gx, s)
                except Exception as e:
                    log(f"spread: {s} refinement failed ({e})")
            if half is None:
                half = halves[s]
                if half.shape[1] < 16:
                    log(f"spread: {s} half too narrow, using the whole spread")
                    half = page
            if prof["crop"]:
                try:
                    half = geometry.trim_background(half)
                except Exception as e:
                    log(f"spread: trim failed ({e})")
            out_name = name if side else f"{name}-{s}"
            r = _finish(half, prof, rotation, dpi, output_dir, out_name, finger_edges=(s,), written=written)
            sharp = bl = None
            if lap is not None:
                sw_, sh_ = page.shape[1], page.shape[0]
                xs = (0, gx) if s == "left" else (gx, sw_ - 1)
                half_sp = np.array([[xs[0], 0], [xs[1], 0], [xs[1], sh_ - 1], [xs[0], sh_ - 1]], np.float64)
                try:
                    poly = cv2.perspectiveTransform(half_sp.reshape(-1, 1, 2), np.linalg.inv(m_raw)).reshape(-1, 2)
                except Exception:
                    poly = None
                sharp = sharpness(lap, poly)
                bl = _safe_blur(gray, poly)
            r.update({"side": s, "corners": corners_out, "sharpness": sharp, "blur": bl})
            results.append(r)
    else:
        if method != "manual":
            layout_hint = _spread_hint(page)
        if prof["crop"] and method != "manual":
            try:
                page = geometry.trim_background(page)
            except Exception as e:
                log(f"trim failed ({e})")
        r = _finish(page, prof, rotation, dpi, output_dir, name, finger_edges=("left", "right"), written=written)
        sharp = sharpness(lap, np.asarray(c) * raw_wh) if lap is not None else None
        bl = _safe_blur(gray, np.asarray(c) * raw_wh) if gray is not None else None
        r.update({"side": None, "corners": corners_out, "sharpness": sharp, "blur": bl})
        results.append(r)
    # stable key order as in the contract
    ordered = [
        {k: r[k] for k in ("side", "image", "thumb", "width", "height", "corners", "sharpness", "blur")} for r in results
    ]
    if layout_hint:
        log(f"layout hint: this looks like a {layout_hint} shot (profile says {prof['layout']})")
    return {"pages": ordered, "layout_hint": layout_hint}
