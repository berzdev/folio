# Image processing (worker)

`worker/folio_worker.py` turns raw camera shots into finished pages and assembles pages into
PDFs. `foliod` runs it as a short-lived subprocess per job. The interface (arguments, JSON
on stdout, logs on stderr) is defined in [api.md → Worker contract](api.md#worker-contract-internal).

```
worker/
├── folio_worker.py      CLI entry point (capabilities | process | export-pdf)
├── folio/
│   ├── detect.py        page outline detection
│   ├── spread.py        book spreads: per-page outline after the fold is found
│   ├── fingers.py       conservative removal of fingers at the outer page margins
│   ├── geometry.py      warp, deskew, gutter, trimming, rotation
│   ├── enhance.py       flat-field, illumination, color/gray/bw
│   ├── pipeline.py      the `process` command
│   ├── export.py        the `export-pdf` command (img2pdf + ocrmypdf)
│   ├── caps.py          the `capabilities` command
│   └── imgio.py         JPEG 4:4:4 / 1-bit PNG writing with DPI
├── tests/               pytest, synthetic images (no binary fixtures)
└── requirements.txt
```

## Installation

`packaging/install.sh` creates a venv with `requirements.txt` in `/opt/folio/venv` and installs the
OCR programs from the distribution (see [install.md](install.md)). By hand, either distribution packages:

```bash
sudo apt-get install -y python3-opencv python3-numpy python3-img2pdf \
                        ocrmypdf tesseract-ocr-deu tesseract-ocr-eng
python3 -I worker/folio_worker.py capabilities
```

or a virtualenv:

```bash
cd worker && python3 -m venv .venv && .venv/bin/pip install -r requirements.txt
.venv/bin/pip install pytest pypdf && .venv/bin/python -m pytest -q tests
```

OCR is optional. It needs the `ocrmypdf` and `tesseract` executables plus one
`tesseract-ocr-<lang>` package per language. `capabilities` reports `ocr: true` only if
both executables are found, and `ocr_languages` is exactly what `tesseract --list-langs`
prints (without `osd`).

Always run the worker with `python3 -I` (isolated mode): user site-packages and environment
variables like `PYTHONPATH` cannot change its behavior. The script adds only its own
directory to `sys.path`.

## Exit codes and errors

| Code | Meaning |
|---|---|
| 0 | success; result JSON on stdout (last line) |
| 1 | bad input (including invalid command-line arguments) or processing failed; stdout gets `{"error": "..."}` |
| 2 | missing dependency (OpenCV/numpy for `process`, img2pdf or ocrmypdf/tesseract for `export-pdf`); stdout gets `{"error": "..."}` |

Everything else (each step, the detection method, the deskew angle, fallbacks) is logged
to stderr with a timestamp prefix.

## The `process` pipeline

The worker never fails a page because a step could not do its job. Detection, deskew,
gutter search and tone processing each have a fallback, and it is logged. Only an
unreadable input file or an unwritable output directory produces exit code 1.

1. **Load** the JPEG (BGR, 8 bit).
2. **Flat-field** (`profile.flatfield` and `--flatfield calib.jpg`): the calibration shot of
   the empty mat is converted to gray, blurred hard (σ = 12 px at 256 px width) and normalized
   to its maximum. The raw image is divided by this *shape* of the illumination. The mat's
   reflectance does not matter, only the light fall-off and LED hotspot. Gain is capped at
   about 3×.
3. **Page outline** (`profile.crop`, no `--corners`), at 1000 px width:
   * *paper* candidates: a whiteness map `V − k·S` (bright *and* unsaturated) is
     Otsu-thresholded for k = 1.2, 2, 3, then closed and opened morphologically so text does
     not punch holes into the page.
   * *foreground* candidates: the frame border (3 % band) is clustered into 8 Lab colors:
     desk, tablecloth pattern, floor, the hands holding the book. Everything far (ΔE > 22)
     from all of them is foreground. Bright neutral border pixels are left out of the model,
     so a white page touching the frame edge is not learned as background. A *colored* page
     (yellow phone-book pages, pink ad pages, a red cover) that runs out of the frame does end
     up in the border clusters, so every cluster is checked against the middle of the frame
     (central 25 % × 25 %, where the book lies): a cluster that also covers ≥ 10 % of the
     middle and is clearly colored (chroma ≥ 30) or light paper, or covers ≥ 3 % of it and is
     saturated print (chroma ≥ 45: cloth, wood and skin never are), or is concentrated in a few
     border segments (where the book touches the edge), is paper and is dropped from the model.
     Measured: paper clusters L 172–209 or chroma 21–89, cloth L 120–166 with chroma ≤ 14 spread
     along the border, hands chroma 15–23. If the border is mostly paper, this generator is
     skipped. The soft distance map also raises the whiteness map (pixels far from all
     background colors count as page), which helps colored pages in the paper candidates.
     Two variants per closing size (21, 45 px): *foreground*, and *foreground-cut*, opened with
     a 41 px ellipse. The opening cuts hands and arms off the page at the narrow wrist/finger
     bridge where they cross the page edge, so the outline follows the paper edge, not the
     hand (gs `zdttdtgy`, `37r32zkr`, bb `tpf53exa`). Both compete in the score.
     The background model depends only on the frame; a spread runs detection three times on
     it (whole spread, then each page), so it is computed once and cached by frame content.
     On the real book scan (book held flat by hand, colored register tabs, dark floor at the
     bottom) this is the generator that finds the whole spread. The paper mask breaks up on
     colorful pages and merges with the hands. Regression test:
     `test_yellow_page_touching_the_frame_on_beige_pattern`.
   * *edge* candidates: Canny with median-relative thresholds, dilated and closed. They are
     only a fallback (score × 0.9) because they merge with any clutter.
   * Each contour becomes a quadrilateral. Its convex hull goes through `approxPolyDP`, and
     if that does not give 4 points, through `minAreaRect`.
   * Score = area share (0.5) + fit³ (1.2) + whiteness contrast against a ring around the
     outline (1.5) + rectangularity (0.3). Quadrilaterals under 8 % of the frame, concave
     ones, or ones with corners worse than about 60° are rejected. The *fit* term is the
     **IoU** of blob and quadrilateral, so it is symmetric: a blob merged with hands or cables
     is much larger than its quadrilateral and scores low. (An earlier "blob area / quad area,
     capped at 1" rated exactly those cases as perfect.)
   * This works on the dark CZUR mat, on light patterned desks, and with hands at the sides.
   * If nothing qualifies, the whole frame is used and a stderr line says so.
   * Corners are reported normalized 0..1 in raw-image coordinates, TL, TR, BR, BL, and
     returned as `corners` so the UI can show and edit them. If `--corners` is given,
     detection is skipped.
4. **Perspective warp** at native resolution: the output size is the longer of each pair of
   opposite edges, with cubic interpolation. There is no resampling to a fixed paper size,
   so no detail is lost or invented.
5. **Spread** (`layout: "spread"`):
   * **Orientation.** The fold runs across the text lines. The warped spread is cut into
     160 px tiles (at 1000 px). In each tile with ink, the projection profile across text lines
     alternates sharply, while the one along the lines does not, so each tile votes horizontal
     or vertical (log ratio > 0.3). The profiles are smoothed (Gaussian σ = 2 px) so letter
     stems in a line of text do not look like line structure, and each direction takes its best
     value over the ink mask rotated by ±2° and ±4° (a skewed page smears its lines otherwise).
     If one direction leads by more than 15 % of the tiles, it decides: vertical text means the
     book lies rotated by 90°, and the spread is turned to landscape. Only if the vote is
     unclear does the outline's aspect ratio decide. The aspect ratio alone fails for spreads
     of narrow pages and for outlines that catch only part of the book (it turned the real shot
     `9eqqp9aa` sideways). The other way round, a *clearly landscape* outline (aspect > 1.15)
     is two portrait pages side by side; one page with vertical text (an ad set sideways, a page
     of narrow index columns) must not turn the whole spread (bb `medx57ay`). So a vertical vote
     against a landscape outline only turns the spread if *both* halves, checked on their own,
     read vertically. Regression test: `test_spread_with_one_vertical_text_page_stays_upright`.
   * **Fold search.** Brightness is max(B, G, R) (HSV value), not luma: a yellow, red or blue
     page is about as bright as white paper in its own channel, so white lettering on a colored
     page does not turn the gaps between letters into fake folds, while the fold shadow darkens
     all channels (`test_fold_on_yellow_pages_with_white_lettering`).
     Paper-brightness profiles across the spread: the 90th percentile per
     column (mostly ignores text), each in three horizontal bands (top 2–20 %, middle 20–80 %,
     bottom 80–98 %). A 1-D grey closing over 0.6 % of the width removes printed column rules
     (1–2 px at 800 px, dark over the full height); the fold of a book, even pressed flat by
     hand, is wider. A light Gaussian blur follows. For each x in the central band (35–65 %)
     and each profile there are two valley depths, each = min(brightest paper within the
     window left, within the window right) − brightness at x: a near window (2.5 %) for a
     flat-pressed fold (narrow dip) and a wide one (12 %) for a curved book's broad shadow.
     The per-band depths are max-filtered over ±1 %, because a dark column ending at the fold
     shifts the dip slightly between bands. Score = 2 × min over bands (near) + median (near)
     + median (wide) − 0.4 gray levels per percent of distance from the center. The minimum
     matters most: a fold runs through the whole height including the blank top margin, while
     a column of photos, a dark jacket in a spread-wide photo, or a printed rule does not. The
     position is then refined within ±1.5 % on the unfiltered near depth. Below 4 gray levels
     of depth the split is exactly in the middle. Measured on real shots: 0.46–0.51.
     Regression tests: `test_gutter_ignores_column_rules`,
     `test_gutter_falls_back_to_center_without_fold`.
   * **Fragment check.** If the outline covers < 30 % of the frame *and* the foreground outside
     it is > 8 % of the frame and > 60 % of the outline's own area, the outline is one ad box or
     page fragment of a bigger book. This happens with salmon-colored pages close to the
     background color. The full frame is used instead, giving both complete pages with some
     background, not two sideways fragments. A small booklet alone on the desk is not
     affected (`test_fragment_rule`).
   * **Per-page outline.** An open book is not one flat rectangle: both pages are tilted and
     bent differently around the fold. A single quadrilateral for the whole spread cuts off
     an outer edge and leaves the pages skewed. So after the fold is found, each page is
     detected again in the raw image. The search is limited to its side of the fold line,
     inside the half grown by 6 % of the frame, because pages often stick out of the spread
     outline. The page then gets its own perspective correction, with a 1.5 % safety margin
     on the three outer sides (the paper mask tends to stop a few pixels short where colored
     print reaches the edge). If the outline is implausible (area outside 0.75–1.5× the
     half, on the wrong side of the fold, or opposite edges more than 3° from parallel, as
     when the mask stopped at a red tab on the top edge), the plain half of the warped spread
     is used.
     The refinement is skipped with `--corners`; manual corners always mean the outline of
     the whole spread. `corners` in the result is always the spread outline.
   * Each page is then trimmed (3b). `--side` produces only that page, under the plain name.
   * 5b. **Fingers** (only with `crop` on and `color` ≠ `original`): see "Finger removal" below.
     For a spread only the outer edge of each page is checked, for a single page left and right.
   * 3b. **Trimming**: leftover background along the borders (darker than 72 % of the paper
     level) is cut away, at most 12 % per side.
6. **Deskew** (`profile.deskew`): projection profile on an adaptive-threshold ink mask at
   1000 px. Rotation is searched over ±5° in 0.5° steps, then refined in 0.1° steps, using
   the sum of squared row-profile differences over the central 76 % of the rotated mask.
   Near the borders, rotation moves ink and page-edge strips in and out of the frame, and
   that used to pull the estimate towards the maximum angle. It only corrects if this improves the
   un-rotated score by at least 2 %. Uncovered corners are filled white.
7. **Tone** (`profile.color`):
   * `color`: illumination normalization (divide by a text-free background estimate:
     dilate, median, blur; gain limited so photos are not blown out), white balance on the
     brightest 25 % (gains capped to 0.8–1.25), gentle levels (black point at the 0.5th
     percentile, at most 60; paper at the 90th percentile maps to white; gamma 1.1), mild
     unsharp mask.
   * `gray`: the same in grayscale.
   * `bw`: illumination normalization, 3×3 blur, then **Sauvola** (k = 0.2, a window of
     about 4 mm = dpi/6 px). Anything brighter than 200 is forced to paper so blank areas
     stay clean. Ink specks smaller than about 6 px at 300 dpi are removed. The page is
     saved as a **1-bit PNG**.
   * `original`: geometry only, colors untouched.
8. **Rotation** (`--rotation` 0/90/180/270, clockwise) is applied last, to the finished page.
9. **Save**: JPEG quality 92 with **4:4:4** chroma (no color fringes on colored text), or a
   1-bit PNG. Both carry **279 dpi**. The CZUR Shine Ultra Pro sees about 420 mm across its
   4608 px sensor, and 4608 / (420 / 25.4) ≈ 279. Because the warp keeps native scale, PDFs
   come out at the physical page size. `--dpi N` overrides this (for example for another
   scanner model). The thumbnail is a 400 px wide JPEG. Files are written to `*.tmp` and
   renamed, so foliod never sees half-written pages.

## Sharpness and blur

Every page in the `process` result carries `"sharpness"`: the variance of the Laplacian of the
grayscale raw, downscaled to half resolution, inside this page's region of the raw (the whole
frame if there is no outline). That costs about 30 ms. The value depends on content: on the
82-shot phone-book scan, text pages reach 5,000–11,000 and photo-heavy pages 1,100–2,500, while
a motion-blurred shot is below 100. So a fixed threshold of a few hundred catches real blur
without flagging photo pages. Comparing with the neighboring shots of the same book is more
sensitive than any fixed threshold.

`"blur"` (0 = sharp … 1 = very blurry, or null if the page has no structure to judge) is meant
to be content-independent. On the raw grayscale (no resampling of the page), central 70 % of
the page's bounding box, 128 px tiles: per tile the mean |second derivative| at 1/2 resolution
is divided by the one at 1/8 resolution (×4 for the scale), separately for x and y, minimum of
the two. A sharp edge keeps its curvature at the fine scale, a defocused one loses it, while
ink density cancels out. Only tiles with real ink count (contrast ≥ 60 gray levels and at
least half the contrast of the strongest tiles; show-through on a blank page is soft by
nature). The page value is the mean of the best 10 % of the tiles (at least 3): a sharp page
has at least some crisp text, photos and soft print on it do not count against it. Mapping:
blur = clip((0.22 − v) / 0.13, 0, 1). About 40 ms per page.

Measured on 223 pages of three test books (12 known-blurry, 1 slightly blurry, the rest sharp):
defocused pages 0.74–1.0 (two mildly blurry right pages 0.50), sharp pages 0–0.63 with two
exceptions, a left page made only of large-print ads and photos (0.89) and a page whose content
is a soft printed photo (0.79). **Recommended threshold: 0.7.** The limitation: the ratio
depends somewhat on stroke width, so a page with only large print and photos reads blurrier
than it is. Synthetic text without camera sharpening also reads higher (about 0.45 when sharp),
hence the loose bound in `test_blur_is_content_independent`.

## Output contract additions

The `process` result (see api.md → Worker contract) has two additions, both always present:

```text
{"pages": [{..., "sharpness": 5850.0, "blur": 0.0}], "layout_hint": null}
```

* `pages[].blur`: 0..1 or null, see "Sharpness and blur". Key order per page: side, image,
  thumb, width, height, corners, sharpness, blur.
* `layout_hint`: `"single"`, `"spread"` or null. A hint that the profile's layout does not fit
  the shot; the pages are produced as asked regardless. Deliberately conservative (no hint on
  normal spreads, ad pages, blank pages or covers):
  * spread mode → `"single"` if the outline, after the orientation decision, is upright
    portrait (height > 1.15 × width) and no clear fold was found (depth < 4). A real spread is
    landscape once its text is upright. Example: gs `s7d7yqf8`, a single back cover shot in
    spread mode. Not set with manual `--corners`.
  * single mode → `"spread"` if the outline is landscape with aspect ≥ 1.3, there is a deep
    fold (depth ≥ 8 gray levels) in the central 40–60 %, and the text reads horizontally.
  * Over the three test books (130 shots) the only hint is `s7d7yqf8` → `"single"`.
  Regression test: `test_layout_hint`.

## Finger removal

People hold books flat with their thumbs on the outer margins. `folio/fingers.py` removes such
fingers, but only when it is sure. A blob counts as a finger only if *all* of these hold:

* **Skin colored** (at 1000 px, Lab): per pixel a* 138–178 and chroma ≤ 58; the blob's mean
  chroma ≤ 50 and its hue 10–50°. Measured on real shots: fingers have chroma 29–42 and hue
  21–36°. The red register tabs printed at a phone book's edge have chroma 65–87 and are
  rejected. The beige tablecloth and yellowed paper are not red enough.
* It **touches the outer page edge** (within 1 %). A finger comes from outside the page.
* **Finger-sized**: 0.05–5 % of the page area, reaching at most 22 % into the page.
* **No printed content inside its convex hull**: at most 0.3 % dark pixels that are not
  reddish. This rejects photographed people (eyes, hair) and fingers lying on text. A
  finger's own shaded side stays reddish and does not count.

The hull, grown by about 1 % to include the soft shadow, is filled with the median color of
the paper around it. Inside the hull everything is replaced (nails and highlights included).
In the grown rim only skin-colored and neutral (paper/shadow) pixels are replaced. Neutral dark
ink and colored print such as tabs or logos next to the finger are never overwritten. Text
that was *under* the finger cannot be recovered; the area just becomes blank paper. On the
real scan this removes the thumbs on most spreads, and no printed content was touched in the
checked shots. A faint outline can remain where the rim pixels are neither skin nor neutral;
that is the conservative choice. Tests: `test_finger_*` (finger removed with ink pixels
bit-identical; finger on the fold side, photographed face, red tab and finger on text are left
alone; nothing happens with `original` or without `crop`).

## `export-pdf`

* **img2pdf** embeds the JPEG/PNG data **without re-encoding** (lossless) and sizes each
  PDF page from the image DPI. It gets the file paths and writes straight into a temp file
  next to the output, so the book is held in RAM only once. `--title` and producer `folio`
  go into the PDF metadata. `export-pdf` needs only img2pdf (plus ocrmypdf/tesseract with
  `--ocr`), not OpenCV.
* With `--ocr`, the result goes through `ocrmypdf --output-type pdfa --optimize 1 --skip-text
  --rotate-pages --rotate-pages-threshold 5 --language <langs> --jobs <min(4, ncpu)>`, which
  produces a searchable PDF/A. Jobs are capped at 4 because OCR of 16 MP pages needs
  0.5–1 GB RAM each.
* **Temp files**: ocrmypdf and Ghostscript need several GB of scratch space for a whole book.
  The worker points `TMPDIR` to a fresh directory in **`/var/tmp`** (override with
  `FOLIO_OCR_TMP`). Why not `/tmp`: it is often a small RAM disk (tmpfs), so a 160-page book
  failed with "Disk quota exceeded". Why not the data dir: Ubuntu's AppArmor profile for `gs`
  only allows temp files in `/tmp` and `/var/tmp` ("Could not open temporary file",
  `apparmor="DENIED" … profile="gs"` in `dmesg`).
* ocrmypdf's stderr goes to a file in that directory (a pipe could fill up and block it).
  On failure the worker reports ocrmypdf's actual error line, not the end of a traceback.
* **Cleanup**: the plain PDF, `<out>.ocr.tmp.pdf` and the `folio-ocr-*` directory are removed
  on success and on any failure. A SIGKILL (daemon timeout/cancel kills the whole process
  group) cannot clean up, so each export first deletes `folio-ocr-*` directories older than
  24 h in the same base directory; the daemon empties `<data>/exports/` at startup.
* `--rotate-pages` uses tesseract's orientation detection (OSD, the `osd` traineddata that
  ships with `tesseract-ocr`) to turn pages that lie 90/180/270° rotated upright before
  recognition. Without it, a book placed sideways on the mat yields garbage text. The
  threshold of 5 is lower than ocrmypdf's default of 14, so dense book pages get fixed
  reliably, while near-empty pages, where the orientation guess is unreliable, are left
  alone. The rotation is lossless (only the PDF `/Rotate` of the page changes). The user's
  `--rotation` from `process` still takes effect first. `--optimize 1` is
  lossless. `--skip-text` leaves pages that already have text alone.
* Progress: one `{"progress": x}` line before and one after assembling the PDF. During OCR, lines come about once a
  second with an estimate (about 4 s per page, capped at 0.97), because ocrmypdf has no
  machine-readable progress. The last line is `{"done": true, "output": "..."}`.
* `--ocr` without ocrmypdf/tesseract → exit code 2 before anything is written.

## Quality decisions

* **Native resolution everywhere.** All analysis runs on downscaled copies (1000 px or
  less). Only the final warp/rotate/tone touches full resolution, once.
* **4:4:4 JPEG at q92** instead of PNG for color/gray: about 1.5–4 MB per page, with no
  visible artifacts on text. Color PNGs would be 5–10× larger.
* **1-bit PNG for bw**: about 0.3 MB per page, sharp at any zoom, and the ideal OCR input.
* **Sauvola, not global Otsu**: handles gradients, gutter shadows and gray stamps. Global
  thresholds lose faint text next to the gutter.
* **No beautification that invents content** (no super-resolution, no AI inpainting).
  Book-curve dewarping is not implemented yet; a curved line near the gutter is the known
  weak spot (see "Future").

## Performance

Full-res 4608×3456 frame, whole process call including Python start-up and saving:

| Mode | 8-vCPU VM (pip OpenCV 5.1) | i7-4770R mini PC (apt OpenCV 4.10, Python 3.14) |
|---|---|---|
| color | 0.98 s | 1.30 s |
| gray | 0.48 s | 0.91 s |
| bw | 1.31 s | 1.82 s |
| original | 0.49 s | 0.91 s |
| spread, color (2 pages) | 0.78 s | 2.35 s median, 2.84 s max over an 82-spread book (outline candidates, orientation, fold bands, per-page refinement, fingers, sharpness); measured before the changes below |
| spread, bw (2 pages) | 1.07 s | 1.83 s |

Importing cv2 and numpy takes 0.1–0.4 s of that.

Colored-page/hand detection, orientation check per half, blur and layout hint (December
2026): on the 8-vCPU VM, 10 mixed spreads processed one after another, the median went from
1.51–1.54 s to 1.37–1.38 s (max 1.81–1.89 s → 1.44–1.46 s). It is faster because the background
model is computed once per frame instead of three times; the new steps cost less than that
saves. OCR export (ocrmypdf, deu) on the mini PC
takes about 3.4 s per dense page (164 pages in 9 minutes).

## Future

* Book-curve dewarping (text-line based).
* Inpainting instead of a flat fill for fingers that cover printed content (today left alone).
* Spread outline for pages whose color is close to the background (salmon pages: today the
  full-frame fallback, or with *foreground-cut* an outline that can miss the top margin, tb
  `gyswt7xj`).
* Feed per-scanner field-of-view into `--dpi` from the device profile.
* TIFF (G4) export alongside PDF.
