"""Tone processing: flat-field, illumination normalization, color/gray/bw output."""

from __future__ import annotations

import cv2
import numpy as np

from .log import log


def flatfield(img: np.ndarray, calib: np.ndarray) -> np.ndarray:
    """Divide by the smoothed lighting profile measured on the empty mat.

    The mat is dark, so only the *shape* of the illumination is used: the calibration shot
    is converted to gray, heavily blurred and normalized to its maximum. Dividing by it
    flattens light fall-off and the LED hotspot without depending on the mat's reflectance.
    """
    h, w = img.shape[:2]
    cg = calib if calib.ndim == 2 else cv2.cvtColor(calib, cv2.COLOR_BGR2GRAY)
    small = cv2.resize(cg, (256, max(1, int(256 * cg.shape[0] / cg.shape[1]))), interpolation=cv2.INTER_AREA)
    small = small.astype(np.float32)
    small = cv2.GaussianBlur(small, (0, 0), sigmaX=12)
    small = np.maximum(small, 1.0)
    prof = small / float(small.max())
    prof = np.clip(prof, 0.35, 1.0)  # never amplify more than ~3x
    prof = cv2.resize(prof, (w, h), interpolation=cv2.INTER_CUBIC)
    out = img.astype(np.float32) / (prof[:, :, None] if img.ndim == 3 else prof)
    return np.clip(out, 0, 255).astype(np.uint8)


def background(gray: np.ndarray) -> np.ndarray:
    """Estimate the paper/illumination level per pixel (float32, same size as gray)."""
    h, w = gray.shape
    scale = 512.0 / max(h, w)
    small = cv2.resize(gray, (max(1, int(w * scale)), max(1, int(h * scale))), interpolation=cv2.INTER_AREA)
    k = max(3, int(max(small.shape) / 40) | 1)
    bg = cv2.dilate(small, cv2.getStructuringElement(cv2.MORPH_ELLIPSE, (k, k)))  # remove text
    bg = cv2.medianBlur(bg, (k * 2 + 1) if k * 2 + 1 <= 255 else 255)
    bg = cv2.GaussianBlur(bg.astype(np.float32), (0, 0), sigmaX=k)
    # pictures/dark areas would make the background dark and get blown out; limit the gain
    paper = float(np.percentile(bg, 95))
    bg = np.maximum(bg, paper * 0.55)
    return cv2.resize(bg, (w, h), interpolation=cv2.INTER_CUBIC)


def normalize_illumination(img: np.ndarray) -> np.ndarray:
    """Make the paper uniformly bright: divide by the estimated background."""
    gray = img if img.ndim == 2 else cv2.cvtColor(img, cv2.COLOR_BGR2GRAY)
    bg = background(gray)
    target = 245.0
    gain = target / np.maximum(bg, 1.0)
    out = img.astype(np.float32) * (gain[:, :, None] if img.ndim == 3 else gain)
    return np.clip(out, 0, 255).astype(np.uint8)


def white_balance(img: np.ndarray) -> np.ndarray:
    """Scale channels so the paper (brightest, unsaturated pixels) becomes neutral."""
    sw = min(400, img.shape[1])  # never upscale
    small = cv2.resize(img, (sw, max(1, int(sw * img.shape[0] / img.shape[1]))), interpolation=cv2.INTER_AREA)
    gray = cv2.cvtColor(small, cv2.COLOR_BGR2GRAY)
    sel = gray >= np.percentile(gray, 75)
    if sel.sum() < 50:
        return img
    means = small[sel].reshape(-1, 3).mean(axis=0)
    means = np.maximum(means, 1.0)
    gains = means.mean() / means
    gains = np.clip(gains, 0.8, 1.25)
    out = img.astype(np.float32) * gains[None, None, :]
    return np.clip(out, 0, 255).astype(np.uint8)


def levels(img: np.ndarray, black_pct: float = 0.5, white_level: float = 250.0) -> np.ndarray:
    """Gentle levels: map the darkest ink to near-black and the paper to white, slight gamma."""
    gray = img if img.ndim == 2 else cv2.cvtColor(img, cv2.COLOR_BGR2GRAY)
    sw = min(400, gray.shape[1])
    small = cv2.resize(gray, (sw, max(1, int(sw * gray.shape[0] / gray.shape[1]))), interpolation=cv2.INTER_AREA)
    lo = float(np.percentile(small, black_pct))
    hi = float(np.percentile(small, 90))
    hi = max(hi, lo + 40.0)
    lo = min(lo, 60.0)  # do not crush mid-tones on pages without real black
    x = np.arange(256, dtype=np.float32)
    y = (x - lo) / (hi - lo)
    y = np.clip(y, 0, 1) ** 1.1 * white_level
    y = np.clip(np.where(x >= hi, np.maximum(y, 252), y), 0, 255)
    lut = y.astype(np.uint8)
    return cv2.LUT(img, lut)


def unsharp(img: np.ndarray, amount: float = 0.6, sigma: float = 1.2) -> np.ndarray:
    blur = cv2.GaussianBlur(img, (0, 0), sigma)
    return cv2.addWeighted(img, 1 + amount, blur, -amount, 0)


def color_page(img: np.ndarray) -> np.ndarray:
    out = normalize_illumination(img)
    out = white_balance(out)
    out = levels(out)
    return unsharp(out, 0.5, 1.0)


def gray_page(img: np.ndarray) -> np.ndarray:
    gray = cv2.cvtColor(img, cv2.COLOR_BGR2GRAY) if img.ndim == 3 else img
    out = normalize_illumination(gray)
    out = levels(out)
    return unsharp(out, 0.5, 1.0)


def sauvola(gray: np.ndarray, window: int, k: float = 0.25, r: float = 128.0) -> np.ndarray:
    """Sauvola threshold; returns boolean mask True = paper (white)."""
    g = gray.astype(np.float32)
    mean = cv2.boxFilter(g, -1, (window, window), borderType=cv2.BORDER_REPLICATE)
    sq = cv2.boxFilter(g * g, -1, (window, window), borderType=cv2.BORDER_REPLICATE)
    std = np.sqrt(np.maximum(sq - mean * mean, 0))
    t = mean * (1 + k * (std / r - 1))
    return g > t


def bw_page(img: np.ndarray, dpi: int) -> np.ndarray:
    """High quality binarization. Returns boolean array, True = white paper."""
    gray = cv2.cvtColor(img, cv2.COLOR_BGR2GRAY) if img.ndim == 3 else img
    gray = normalize_illumination(gray)
    gray = cv2.GaussianBlur(gray, (3, 3), 0)  # suppress JPEG/sensor noise before thresholding
    window = max(15, int(dpi / 6) | 1)  # ~4 mm neighbourhood
    white = sauvola(gray, window, k=0.2)
    # Uniform paper areas: Sauvola can produce noise where std ~ 0 -> force paper if bright
    white |= gray > 200
    # remove speckles: tiny ink components
    ink = (~white).astype(np.uint8)
    n, labels, stats, _ = cv2.connectedComponentsWithStats(ink, connectivity=8)
    min_area = max(4, int((dpi / 300.0) ** 2 * 6))
    small = np.where(stats[1:, cv2.CC_STAT_AREA] < min_area)[0] + 1
    if small.size:
        lut = np.zeros(n, dtype=bool)
        lut[small] = True
        white[lut[labels]] = True
    log(f"bw: window {window}, removed {small.size} speckles")
    return white
