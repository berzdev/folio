import json
import os
import subprocess
import sys

import cv2
import numpy as np
import pytest

HERE = os.path.dirname(os.path.abspath(__file__))
ROOT = os.path.dirname(HERE)
sys.path.insert(0, ROOT)
sys.path.insert(0, HERE)

from folio import detect, fingers, geometry, pipeline  # noqa: E402
from synth import SKIN, TAB_RED, add_finger, colored, make_page, make_spread, place, text_page  # noqa: E402

WORKER = os.path.join(ROOT, "folio_worker.py")


def run(*args, check=True):
    p = subprocess.run([sys.executable, "-I", WORKER, *args], capture_output=True, text=True)
    if check and p.returncode != 0:
        raise AssertionError(f"worker failed ({p.returncode}): {p.stdout}\n{p.stderr}")
    return p


def last_json(stdout: str) -> dict:
    return json.loads(stdout.strip().splitlines()[-1])


def save(tmp_path, name, img):
    path = str(tmp_path / name)
    cv2.imwrite(path, img, [cv2.IMWRITE_JPEG_QUALITY, 92])
    return path


@pytest.mark.parametrize("background", ["dark", "light"])
def test_corner_detection(background):
    frame, truth = place(make_page(), background=background)
    d = detect.detect_page(frame)
    err = np.abs(d.corners - truth).max()
    assert d.method != "full-frame"
    assert err < 0.015, f"corner error {err:.4f} ({d.method})\n{d.corners}\n{truth}"


def test_detection_falls_back_on_empty_frame():
    frame = np.full((3456, 4608, 3), 30, np.uint8)
    d = detect.detect_page(frame)
    assert d.method == "full-frame"


@pytest.mark.parametrize("angle", [-3.0, -1.2, 0.0, 2.0, 4.0])
def test_deskew(angle):
    page = make_page(angle=angle)
    est = geometry.estimate_skew(page)
    # rotating the content by +angle needs a correction of -angle
    assert abs(est + angle) <= 0.3, f"estimated {est} for content angle {angle}"


def test_gutter():
    spread = make_spread()
    gx = geometry.find_gutter(spread)
    assert abs(gx - spread.shape[1] / 2) < spread.shape[1] * 0.01


@pytest.mark.parametrize("rules", [(0.30,), (0.28, 0.32), (0.30, 0.37), (0.63, 0.70)])
def test_gutter_ignores_column_rules(rules):
    """Regression (real phone book): a dense column rule near 30 % plus a darker left page used to
    win over the real fold. The fold is a wide brightness valley, a rule is a thin dark line."""
    spread = make_spread(rules=rules, left_falloff=0.45, fold_depth=0.12)
    gx = geometry.find_gutter(spread)
    assert abs(gx - spread.shape[1] / 2) < spread.shape[1] * 0.01, (rules, gx / spread.shape[1])


def test_gutter_falls_back_to_center_without_fold():
    page = make_page()
    spread = np.hstack([page, page])  # no shading at all, only rules
    cv2.rectangle(spread, (int(spread.shape[1] * 0.4), 100), (int(spread.shape[1] * 0.4) + 6, 1600), (0, 0, 0), -1)
    gx = geometry.find_gutter(spread)
    assert abs(gx - spread.shape[1] / 2) < spread.shape[1] * 0.02


def test_process_spread_with_rules_gives_equal_halves(tmp_path):
    spread = make_spread(rules=(0.30,), left_falloff=0.45, fold_depth=0.12)
    frame, _ = place(spread, corners=[[500, 600], [4100, 650], [4080, 2900], [520, 2860]], background="light")
    raw = save(tmp_path, "raw.jpg", frame)
    res = last_json(run("process", "--input", raw, "--output-dir", str(tmp_path), "--name", "s",
                        "--profile", json.dumps({"layout": "spread", "flatfield": False})).stdout)
    wl, wr = (p["width"] for p in res["pages"])
    assert 0.85 < wl / wr < 1.18, (wl, wr)


def test_process_single_color(tmp_path):
    frame, truth = place(make_page(angle=1.5))
    raw = save(tmp_path, "raw.jpg", frame)
    out = tmp_path / "out"
    res = last_json(run("process", "--input", raw, "--output-dir", str(out), "--name", "p1",
                        "--profile", json.dumps({"color": "color"})).stdout)
    assert len(res["pages"]) == 1
    p = res["pages"][0]
    assert p["side"] is None and p["image"].endswith("p1.jpg") and os.path.isfile(p["thumb"])
    assert np.abs(np.array(p["corners"]) - truth).max() < 0.015
    img = cv2.imread(p["image"])
    assert img.shape[1] == p["width"] and img.shape[0] == p["height"]
    # page is portrait and about the warped size (no downscaling)
    assert p["height"] > p["width"] > 1700
    # paper is white after illumination normalization (even with the hotspot gradient)
    gray = cv2.cvtColor(img, cv2.COLOR_BGR2GRAY)
    assert np.percentile(gray, 60) > 235


def test_process_bw_is_1bit_png(tmp_path):
    frame, _ = place(make_page())
    raw = save(tmp_path, "raw.jpg", frame)
    res = last_json(run("process", "--input", raw, "--output-dir", str(tmp_path), "--name", "bw",
                        "--profile", json.dumps({"color": "bw"})).stdout)
    path = res["pages"][0]["image"]
    assert path.endswith(".png")
    from PIL import Image

    im = Image.open(path)
    assert im.mode == "1"
    dpi = im.info.get("dpi")
    assert dpi and round(dpi[0]) == 279
    a = np.array(im.convert("L"))
    ink = (a < 128).mean()
    assert 0.03 < ink < 0.5, ink  # text survived, no black flood


def test_process_spread(tmp_path):
    frame, _ = place(make_spread(), corners=[[500, 600], [4100, 650], [4080, 2900], [520, 2860]])
    raw = save(tmp_path, "raw.jpg", frame)
    res = last_json(run("process", "--input", raw, "--output-dir", str(tmp_path), "--name", "s",
                        "--profile", json.dumps({"layout": "spread"})).stdout)
    pages = res["pages"]
    assert [p["side"] for p in pages] == ["left", "right"]
    assert pages[0]["image"].endswith("s-left.jpg") and pages[1]["image"].endswith("s-right.jpg")
    for p in pages:
        assert p["height"] > p["width"]  # each half is a portrait page
    # --side produces only that half under the plain name
    res = last_json(run("process", "--input", raw, "--output-dir", str(tmp_path), "--name", "r",
                        "--profile", json.dumps({"layout": "spread"}), "--side", "right").stdout)
    assert len(res["pages"]) == 1 and res["pages"][0]["side"] == "right"
    assert res["pages"][0]["image"].endswith("r.jpg")


def test_manual_corners_and_rotation(tmp_path):
    frame, truth = place(make_page())
    raw = save(tmp_path, "raw.jpg", frame)
    res = last_json(run("process", "--input", raw, "--output-dir", str(tmp_path), "--name", "m",
                        "--profile", json.dumps({"color": "original", "deskew": False}),
                        "--corners", json.dumps(truth.tolist()), "--rotation", "90").stdout)
    p = res["pages"][0]
    assert p["width"] > p["height"]  # portrait page rotated by 90
    assert np.abs(np.array(p["corners"]) - truth).max() < 1e-4


def test_garbage_input_fails_cleanly(tmp_path):
    bad = tmp_path / "bad.jpg"
    bad.write_bytes(b"not an image")
    p = run("process", "--input", str(bad), "--output-dir", str(tmp_path), "--name", "x", check=False)
    assert p.returncode == 1
    assert "error" in last_json(p.stdout)


def test_capabilities():
    caps = last_json(run("capabilities").stdout)
    assert caps["opencv"] is True and caps["img2pdf"] is True
    assert isinstance(caps["ocr_languages"], list)


def test_export_pdf(tmp_path):
    files = []
    for i, mode in enumerate(["color", "bw", "gray"]):
        frame, _ = place(make_page(seed=i))
        raw = save(tmp_path, f"raw{i}.jpg", frame)
        res = last_json(run("process", "--input", raw, "--output-dir", str(tmp_path), "--name", f"p{i}",
                            "--profile", json.dumps({"color": mode})).stdout)
        files.append(res["pages"][0]["image"])
    lst = tmp_path / "pages.json"
    lst.write_text(json.dumps(files))
    out = tmp_path / "doc.pdf"
    p = run("export-pdf", "--list", str(lst), "--output", str(out), "--title", "Test")
    lines = [json.loads(l) for l in p.stdout.strip().splitlines()]
    assert lines[-1] == {"done": True, "output": str(out)}
    assert any("progress" in l for l in lines)
    from pypdf import PdfReader

    r = PdfReader(str(out))
    assert len(r.pages) == 3
    # physical size from DPI: an A4-ish page at 279 dpi is about 21 x 30 cm (points: 1/72 in)
    w_pt = float(r.pages[0].mediabox.width)
    assert 450 < w_pt < 700


def test_export_ocr_missing_dependency(tmp_path, monkeypatch):
    frame, _ = place(make_page())
    raw = save(tmp_path, "raw.jpg", frame)
    res = last_json(run("process", "--input", raw, "--output-dir", str(tmp_path), "--name", "p").stdout)
    lst = tmp_path / "pages.json"
    lst.write_text(json.dumps([res["pages"][0]["image"]]))
    env = dict(os.environ, PATH="/nonexistent")
    p = subprocess.run([sys.executable, "-I", WORKER, "export-pdf", "--list", str(lst), "--output",
                        str(tmp_path / "o.pdf"), "--ocr"], capture_output=True, text=True, env=env)
    assert p.returncode == 2
    assert "error" in last_json(p.stdout)


# --- orientation -----------------------------------------------------------------------------


def test_text_direction():
    page = make_page()
    assert geometry.text_direction(page) == "h"
    assert geometry.text_direction(cv2.rotate(page, cv2.ROTATE_90_CLOCKWISE)) == "v"
    assert geometry.text_direction(np.full((1000, 800, 3), 250, np.uint8)) is None


def _portrait_text(path):
    img = cv2.imread(path)
    return img.shape[0] > img.shape[1] and geometry.text_direction(img) == "h"


def test_spread_lying_rotated_comes_out_upright(tmp_path):
    """Book lying rotated by 90 degrees: portrait outline, vertical text -> pages upright."""
    spread = cv2.rotate(make_spread(), cv2.ROTATE_90_CLOCKWISE)
    frame, _ = place(spread, corners=[[1300, 150], [3300, 200], [3280, 3300], [1320, 3250]])
    raw = save(tmp_path, "raw.jpg", frame)
    res = last_json(run("process", "--input", raw, "--output-dir", str(tmp_path), "--name", "s",
                        "--profile", json.dumps({"layout": "spread", "flatfield": False})).stdout)
    assert len(res["pages"]) == 2
    for p in res["pages"]:
        assert _portrait_text(p["image"]), p


def test_spread_of_narrow_pages_is_not_rotated(tmp_path):
    """Narrow pages make the spread outline portrait, but the text is horizontal: no rotation
    (the aspect ratio alone used to turn this sideways)."""
    left, right = make_page(w=700, h=1900, seed=3), make_page(w=700, h=1900, seed=4)
    spread = np.hstack([left, right]).astype(np.float32)
    x = np.arange(spread.shape[1], dtype=np.float32)
    spread *= (1.0 - 0.3 * np.exp(-(((x - spread.shape[1] / 2) / 20.0) ** 2)))[None, :, None]
    frame, _ = place(spread.astype(np.uint8), corners=[[1250, 250], [3350, 300], [3330, 3200], [1270, 3150]])
    raw = save(tmp_path, "raw.jpg", frame)
    res = last_json(run("process", "--input", raw, "--output-dir", str(tmp_path), "--name", "s",
                        "--profile", json.dumps({"layout": "spread", "flatfield": False})).stdout)
    for p in res["pages"]:
        assert _portrait_text(p["image"]), p


# --- sharpness ---------------------------------------------------------------------------------


def test_sharpness_in_output_and_lower_when_blurred(tmp_path):
    frame, _ = place(make_page())
    sharp = save(tmp_path, "sharp.jpg", frame)
    blurry = save(tmp_path, "blurry.jpg", cv2.GaussianBlur(frame, (0, 0), 4))
    vals = []
    for raw in (sharp, blurry):
        res = last_json(run("process", "--input", raw, "--output-dir", str(tmp_path), "--name",
                            os.path.basename(raw)[:-4], "--profile", json.dumps({"color": "gray"})).stdout)
        vals.append(res["pages"][0]["sharpness"])
    assert all(isinstance(v, float) for v in vals)
    assert vals[0] > 10 * vals[1], vals


# --- fingers -----------------------------------------------------------------------------------


def _lab(img):
    return cv2.cvtColor(img, cv2.COLOR_BGR2LAB).astype(np.int16)


def test_finger_at_outer_margin_is_removed_text_untouched():
    page = make_page()
    clean = page.copy()
    add_finger(page, "left", cy=0.45)
    out, n = fingers.remove_fingers(page, ("left",))
    assert n == 1
    h, w = page.shape[:2]
    # finger area is paper now (no red left)
    region = _lab(out)[int(h * 0.40):int(h * 0.50), : int(w * 0.05)]
    assert region[:, :, 1].mean() < 134 and region[:, :, 0].mean() > 200
    # every ink pixel of the page is unchanged
    ink = cv2.cvtColor(clean, cv2.COLOR_BGR2GRAY) < 100
    assert np.array_equal(out[ink], page[ink])


def test_finger_on_wrong_edge_or_photo_or_tab_is_left_alone():
    h, w = 1754, 1240
    # finger on the fold side (right edge of a left page) -> only the outer edge is checked
    page = add_finger(make_page(), "right")
    out, n = fingers.remove_fingers(page, ("left",))
    assert n == 0 and np.array_equal(out, page)
    # a photographed face at the outer edge: skin with dark eyes/hair inside -> printed content
    page = make_page()
    cv2.ellipse(page, (60, 800), (110, 140), 0, 0, 360, SKIN, -1)
    cv2.circle(page, (40, 760), 12, (30, 30, 40), -1)
    cv2.circle(page, (100, 760), 12, (30, 30, 40), -1)
    cv2.ellipse(page, (60, 680), (100, 40), 0, 180, 360, (20, 30, 50), -1)  # hair
    out, n = fingers.remove_fingers(page, ("left",))
    assert n == 0 and np.array_equal(out, page)
    # a printed red register tab at the edge: too saturated for skin
    page = make_page()
    cv2.rectangle(page, (w - 90, 1200), (w - 1, 1500), TAB_RED, -1)
    out, n = fingers.remove_fingers(page, ("right",))
    assert n == 0 and np.array_equal(out, page)
    # a finger lying on text (words visible inside its outline) is left alone
    page = add_finger(make_page(), "left", cy=0.5, length=0.2)
    cv2.rectangle(page, (30, 860), (150, 872), (20, 20, 20), -1)
    out, n = fingers.remove_fingers(page, ("left",))
    assert n == 0 and np.array_equal(out, page)


def test_finger_removal_only_with_crop_and_not_original(tmp_path):
    page = add_finger(make_page(), "left")
    frame, truth = place(page)
    raw = save(tmp_path, "raw.jpg", frame)

    def redness(profile):
        res = last_json(run("process", "--input", raw, "--output-dir", str(tmp_path), "--name", "f",
                            "--profile", json.dumps(profile), "--corners", json.dumps(truth.tolist())).stdout)
        img = cv2.imread(res["pages"][0]["image"])
        h, w = img.shape[:2]
        return _lab(img)[int(h * 0.40):int(h * 0.50), : int(w * 0.04), 1].mean()

    assert redness({"color": "color", "deskew": False}) < 134
    assert redness({"color": "original", "deskew": False}) > 140
    assert redness({"color": "color", "crop": False, "deskew": False}) > 140


def test_fragment_rule():
    """Full-frame fallback for spreads only when the outline is a fragment of a bigger object."""
    # a genuinely small booklet alone on the desk: its outline is kept
    small = cv2.resize(make_spread(), (1100, 700))
    frame, truth = place(small, corners=[[1700, 1300], [2900, 1320], [2890, 2080], [1710, 2060]], background="light")
    assert detect.fragment_of_larger_object(frame, truth) is None
    # a big spread, but the outline covers only one ad-box-sized part of it: fragment
    frame, truth = place(make_spread(), corners=[[500, 600], [4100, 650], [4080, 2900], [520, 2860]], background="light")
    part = np.array([[0.15, 0.25], [0.40, 0.25], [0.40, 0.65], [0.15, 0.65]])
    assert detect.fragment_of_larger_object(frame, part) is not None
    assert detect.fragment_of_larger_object(frame, truth) is None


# --- robustness ------------------------------------------------------------------------------


@pytest.mark.parametrize("shape", [(500, 3), (3, 500), (2, 2)])
def test_tiny_and_thin_images_are_not_upscaled(tmp_path, shape):
    img = np.full((*shape, 3), 200, np.uint8)
    raw = save(tmp_path, "thin.png", img)
    for color in ("color", "bw"):
        res = last_json(run("process", "--input", raw, "--output-dir", str(tmp_path), "--name", f"t-{color}",
                            "--profile", json.dumps({"color": color})).stdout)
        th = cv2.imread(res["pages"][0]["thumb"])
        assert th.shape[0] <= max(shape) and th.shape[1] <= max(shape)  # never upscaled
    detect.detect_page(img)  # must not blow up
    assert fingers.remove_fingers(img, ("left", "right"))[1] == 0
    geometry.text_direction(img)


def test_failed_spread_leaves_no_half_result(tmp_path, monkeypatch):
    frame, _ = place(make_spread(), corners=[[500, 600], [4100, 650], [4080, 2900], [520, 2860]])
    raw = save(tmp_path, "raw.jpg", frame)
    out = tmp_path / "out"
    real = pipeline.imgio.save_thumb

    def fail_right(path, img, *a, **k):
        if "right" in os.path.basename(path):
            raise OSError("disk full")
        return real(path, img, *a, **k)

    monkeypatch.setattr(pipeline.imgio, "save_thumb", fail_right)
    with pytest.raises(OSError):
        pipeline.process(raw, str(out), "s", profile={"layout": "spread"})
    assert os.listdir(out) == []


def test_usage_error_follows_contract():
    p = run("process", "--input", "x", check=False)
    assert p.returncode == 1
    assert "required" in last_json(p.stdout)["error"]


def test_export_cleans_up_and_removes_stale_ocr_dirs(tmp_path, monkeypatch):
    from folio import export

    monkeypatch.setenv("FOLIO_OCR_TMP", str(tmp_path))
    stale, fresh = tmp_path / "folio-ocr-old", tmp_path / "folio-ocr-new"
    stale.mkdir()
    fresh.mkdir()
    os.utime(stale, (0, 0))
    lst = tmp_path / "pages.json"
    lst.write_text(json.dumps([save(tmp_path, "p.jpg", make_page())]))
    out_dir = tmp_path / "out"
    with pytest.raises(Exception):
        export.export_pdf(str(lst), str(out_dir / "o.pdf"), title=object())  # fails inside img2pdf
    assert os.listdir(out_dir) == []
    assert not stale.exists() and fresh.exists()


def test_jpeg_of_pure_noise_is_saved(tmp_path):
    # Pillow's optimize=True fails with "Suspension not allowed here" on very detailed images
    from folio import imgio

    img = np.random.default_rng(0).integers(0, 256, (800, 800, 3), np.uint8)
    path = str(tmp_path / "n.jpg")
    imgio.save_jpeg(path, img, 279, quality=100)
    assert cv2.imread(path).shape == img.shape
    assert os.listdir(tmp_path) == ["n.jpg"]


# --- colored pages, mixed text direction, blur, layout hint -------------------------------------

SPREAD_CORNERS = [[500, 600], [4100, 650], [4080, 2900], [520, 2860]]


def _process(tmp_path, frame, name="s", **profile):
    raw = save(tmp_path, f"{name}-raw.jpg", frame)
    prof = {"flatfield": False, **profile}
    return last_json(run("process", "--input", raw, "--output-dir", str(tmp_path), "--name", name,
                         "--profile", json.dumps(prof)).stdout)


@pytest.mark.parametrize("corners", [
    [[0, 300], [2700, 250], [2750, 3455], [0, 3455]],  # touches the left and bottom frame edge
    [[1100, 0], [3300, 0], [3350, 3455], [1050, 3455]],  # touches top and bottom
])
def test_yellow_page_touching_the_frame_on_beige_pattern(corners):
    """A yellow page that runs out of the frame puts its color into the border band, where the
    background model is learned: it must not be taken for background (it used to be, and the
    outline collapsed onto a text block or the whole frame)."""
    frame, truth = place(colored(make_page()), corners=corners, background="light")
    d = detect.detect_page(frame)
    err = np.abs(d.corners - truth).max()
    assert err < 0.02, f"corner error {err:.4f} ({d.method})\n{d.corners}\n{truth}"


def test_fold_on_yellow_pages_with_white_lettering():
    """White headlines on a yellow page: in luma the gaps between letters are deep valleys, in
    max(B, G, R) the yellow paper is as bright as white and only the fold shadow remains."""
    sp = np.hstack([colored(make_page(seed=5), paper=(60, 200, 245), invert=True),
                    colored(make_page(seed=6), paper=(60, 200, 245), invert=True)])
    h, w = sp.shape[:2]
    for i in range(6):
        cv2.putText(sp, "WWW MMM", (int(w * 0.36), 300 + i * 250), cv2.FONT_HERSHEY_SIMPLEX, 6, (250, 250, 250), 25)
    x = np.arange(w, dtype=np.float32)
    shade = 1 - 0.25 * np.exp(-(((x - w * 0.56) / (w * 0.01)) ** 2))
    sp = (sp.astype(np.float32) * shade[None, :, None]).clip(0, 255).astype(np.uint8)
    assert abs(geometry.find_gutter(sp) / w - 0.56) < 0.01


def test_spread_with_one_vertical_text_page_stays_upright(tmp_path):
    """Landscape spread whose right page is an ad set sideways (vertical text) and outvotes the
    short left page: one page must not turn the whole spread; only if both pages read vertically
    is the book lying rotated."""
    left = make_page(seed=7)
    left[600:] = 250  # a short page: a few lines of text, the rest blank
    right = cv2.resize(cv2.rotate(make_page(seed=8), cv2.ROTATE_90_CLOCKWISE), (left.shape[1], left.shape[0]))
    sp = np.hstack([left, right]).astype(np.float32)
    x = np.arange(sp.shape[1], dtype=np.float32)
    sp *= (1 - 0.4 * np.exp(-(((x - sp.shape[1] / 2) / 30.0) ** 2)))[None, :, None]
    frame, _ = place(sp.astype(np.uint8), corners=SPREAD_CORNERS)
    res = _process(tmp_path, frame, layout="spread")
    assert len(res["pages"]) == 2
    for p in res["pages"]:
        assert p["height"] > p["width"], p
    assert _portrait_text(res["pages"][0]["image"])


def test_blur_is_content_independent(tmp_path):
    """blur (0 sharp .. 1 very blurry) separates focus from content: a page with a few lines and
    a full page get about the same value, a defocused page a high one. (sharpness, the Laplacian
    variance, mostly counts ink: it differs by an order of magnitude between the two sharp pages.)
    Synthetic text is a bit softer than a real camera JPEG (no sharpening), hence the loose bound
    for sharp; on real shots sharp pages are mostly 0-0.5."""
    vals, sharp = {}, {}
    for name, rows, sigma in (("dense", (0.07, 0.93), 0), ("sparse", (0.45, 0.52), 0), ("blurry", (0.07, 0.93), 2.5)):
        frame = np.full((3456, 4608), 30, np.uint8)
        frame[300:3100, 1300:3300] = text_page(rows=rows)
        if sigma:
            frame = cv2.GaussianBlur(frame, (0, 0), sigma)
        res = _process(tmp_path, cv2.cvtColor(frame, cv2.COLOR_GRAY2BGR), name=name, color="gray")
        vals[name], sharp[name] = res["pages"][0]["blur"], res["pages"][0]["sharpness"]
        assert 0.0 <= vals[name] <= 1.0
    assert vals["dense"] < 0.65 and vals["sparse"] < 0.65 and vals["blurry"] > 0.9, vals
    assert abs(vals["dense"] - vals["sparse"]) < 0.15, vals
    assert sharp["dense"] > 3 * sharp["sparse"], sharp  # the old measure is content-dependent


def test_blur_is_null_without_structure():
    blank = np.full((3000, 2000), 240, np.uint8)
    assert pipeline.blur(blank, None) is None


def test_layout_hint(tmp_path):
    """layout_hint: null when the profile fits; 'single' for one upright page without a fold shot
    in spread mode; 'spread' for a two-page spread with a deep fold shot in single mode."""
    page, _ = place(make_page())
    spread, _ = place(make_spread(), corners=SPREAD_CORNERS)
    assert _process(tmp_path, page, name="a", layout="single")["layout_hint"] is None
    assert _process(tmp_path, spread, name="b", layout="spread")["layout_hint"] is None
    assert _process(tmp_path, page, name="c", layout="spread")["layout_hint"] == "single"
    assert _process(tmp_path, spread, name="d", layout="single")["layout_hint"] == "spread"
