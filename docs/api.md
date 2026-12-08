# folio API

The daemon `foliod` serves the web UI, a JSON API under `/api`, project files under
`/files`, and a live event stream. Everything the web UI does goes through this API, so
any other client (scripts, a desktop app, Home Assistant, …) can do the same.

Default listen address: `0.0.0.0:8470`. All bodies are JSON (`Content-Type: application/json`).
Errors: HTTP 4xx/5xx with `{"error": "<message>"}`: 400 bad request, 404 unknown project/page/job,
503 no scanner / worker unavailable, 500 disk or file errors. 403 when the `Host` or `Origin` is not
allowed (see [install.md → Security](install.md#security)).

Times are RFC 3339 strings (UTC). IDs are short lowercase strings (`[a-z0-9]{8,}`).

## Data model

```jsonc
// Profile: how captured shots are turned into pages
{
  "color": "color",        // "color" | "gray" | "bw" | "original"
  "layout": "single",      // "single" (one page per shot) | "spread" (book spread -> left + right page)
  "crop": true,            // detect page outline and cut it out (perspective-corrected)
  "deskew": true,          // straighten text lines
  "flatfield": true        // correct uneven lighting with the calibration shot, if one exists
}

// Page
{
  "id": "p7k2m9qa",
  "shot": "s3n8d1xz",               // raw camera shot this page was made from
  "side": null,                     // null | "left" | "right" (spread layout)
  "created": "2026-12-08T11:02:03Z",
  "state": "processing",            // "processing" | "ready" | "error"
  "error": null,                    // message when state == "error"
  "rotation": 0,                    // extra user rotation: 0 | 90 | 180 | 270
  "corners": null,                  // null = automatic; else [[x,y],[x,y],[x,y],[x,y]] normalized 0..1
                                    //   in raw-shot coordinates, order: top-left, top-right, bottom-right, bottom-left
  "detected_corners": [[x,y]x4] | null, // outline found by automatic detection (start point for the crop editor).
                                    //   NOT on every Page: only in GET /api/projects/{id} and in the page_updated
                                    //   event sent when processing finishes. Clients should keep the last value.
  "sharpness": 5850.0,              // sharpness of the raw shot (variance of Laplacian), null until processed
  "blur": 0.12,                     // 0..1 blur estimate (1 = very blurry), null until processed / old workers
  "warnings": ["blurry"],           // "blurry" (book moved) | "duplicate" (looks like the previous shot)
                                    // | "layout" (shot looks like one page but was split as a book, or vice versa)
  "profile": null,                  // null = project profile; else a full Profile override
  "width": 2480, "height": 3508,    // processed size in px (0 while processing)
  "raw": "/files/<project>/raw/<shot>.jpg",
  "image": "/files/<project>/pages/<page>.jpg",   // processed page (.jpg for color/gray/original, .png for bw); null while processing
  "thumb": "/files/<project>/thumbs/<page>.jpg",  // ~400 px wide; null while processing
  "rev": 3                          // increments on every reprocess; append ?v=<rev> to bust caches
}

// Project
{
  "id": "k4w1b8rt",
  "name": "Grundgesetz Kommentar",
  "created": "...", "updated": "...",
  "profile": { /* Profile */ },
  "pages": [ /* Page, in document order */ ]
}
// In list responses `pages` is omitted and these are added instead:
//   "page_count": 12, "cover": "/files/<project>/thumbs/<first page>.jpg" | null
```

## Status

`GET /api/status`

```jsonc
{
  "version": "0.1.0",
  "device": {
    "connected": true,
    "model": "CZUR Shine Ultra Pro",   // human name from the device profile
    "model_id": "czur-et13s",
    "firmware": "YHW_SH1600_2021.04.02A_V316",
    "width": 4608, "height": 3456,     // capture resolution
    "fps": 6.9                          // measured stream rate
  },
  "worker": { "available": true, "ocr": true, "ocr_languages": ["deu", "eng"] },
  "active_project": "k4w1b8rt",          // project that pedal/auto/keyboard captures go to; null if none
  "calibrated": true,                    // a flat-field calibration shot exists
  "storage": { "path": "/var/lib/folio", "free_bytes": 182000000000, "volatile": false }, // volatile = RAM (tmpfs): lost on reboot
  "settings": { /* Settings, see below */ }
}
```

## Live view

| Method | Path | Description |
|---|---|---|
| GET | `/api/stream.mjpg` | `multipart/x-mixed-replace` MJPEG preview, ~1152x864, at the camera rate. Use as `<img src>`. |
| GET | `/api/preview.jpg` | latest preview frame as a single JPEG |
| GET | `/api/snapshot.jpg` | latest full-resolution frame (as delivered by the camera) |

## Events (Server-Sent Events)

`GET /api/events` — `text/event-stream`. Each message has an `event:` name and JSON `data:`.
On connect the server immediately sends one `status` event.

| event | data | when |
|---|---|---|
| `status` | Status object (as `/api/status`) | on connect; whenever device/worker/active project/settings change |
| `trigger` | `{"source": "pedal" \| "ui" \| "key" \| "auto" \| "api", "project": "<id>", "replace": "<page id>" \| null}` | a capture was triggered (fires before the page exists — use it for flash/sound) |
| `page` | `{"project": "<id>", "page": Page, "index": 3}` | a page was added (state usually `processing`) |
| `page_updated` | `{"project": "<id>", "page": Page}` | processing finished, failed, or the page was edited |
| `page_deleted` | `{"project": "<id>", "page": "<page id>"}` | |
| `project` | Project (list form) | project created/renamed/profile changed/reordered |
| `project_deleted` | `{"id": "<id>"}` | |
| `motion` | `{"level": 0.0-1.0, "stable": true}` — level = amount of movement relative to the trigger threshold (0 still, 1 = moving) | ~4x per second while auto-capture is enabled (drives the auto-capture ring) |
| `export` | `{"job": "<id>", "project": "<id>", "state": "running" \| "done" \| "error", "progress": 0.0-1.0, "download": "/api/exports/<job>/download" \| null, "error": null}` | export progress |
| `warning` | `{"project", "page", "index", "kind": "blurry" \| "duplicate" \| "layout", "hint"?: "single" \| "spread"}` | a fresh capture needs attention (offer re-shoot / delete / re-split). Once per shot. `hint` comes with `layout`: what the shot looks like. |
| `error` | `{"message": "..."}` | something the user should see (e.g. capture failed) |

## Projects

| Method | Path | Body | Response |
|---|---|---|---|
| GET | `/api/projects` | | `[Project(list form)]`, newest first |
| POST | `/api/projects` | `{"name": "…", "profile"?: Profile}` | Project (becomes the active project) |
| GET | `/api/projects/{id}` | | Project with pages |
| PATCH | `/api/projects/{id}` | `{"name"?, "profile"?, "order"?: ["<page id>", …]}` | Project. Changing `profile` reprocesses all pages that have no override; `layout` only applies to new captures (a shot stays single or spread). `order` must contain every page id exactly once. |
| DELETE | `/api/projects/{id}` | | `204` |
| PUT | `/api/active` | `{"project": "<id>" \| null}` | Status |

## Capture

`POST /api/projects/{id}/capture` — body (all optional):

```jsonc
{ "replace": "<page id>",   // re-shoot: replace this page (and its spread sibling) in place
  "after":   "<page id>",   // insert after this page instead of appending
  "source":  "ui" | "key" } // shown in the trigger event (default "ui")
```

Response `202 {"shot": "<shot id>"}` once the raw shot is safely on disk. Pages arrive via
`page` events; with `replace`, the old pages are removed first (`page_deleted`) and the new
ones are inserted at the same index (`page`). The pedal, the keyboard
shortcut and auto-capture all capture into the active project (same as calling this endpoint).

## Pages

| Method | Path | Body | Response |
|---|---|---|---|
| PATCH | `/api/projects/{id}/pages/{page}` | `{"rotation"?, "corners"?: [[x,y]x4] \| null, "profile"?: Profile \| null}` | Page (state `processing`, reprocessing starts) |
| DELETE | `/api/projects/{id}/pages/{page}` | | `204` |
| POST | `/api/projects/{id}/pages/{page}/reprocess` | | Page |
| POST | `/api/projects/{id}/pages/{page}/layout` | `{"layout": "single" \| "spread"}` | `{"pages": [Page]}`: the page's shot is processed again as one page or as two halves (fixes a wrong Page/Book choice). The shot's old pages are replaced in place (`page_deleted` + `page` events). |

## Export

`POST /api/projects/{id}/export`

```jsonc
{ "format": "pdf",            // "pdf" | "zip"
  "ocr": true,                // pdf only: searchable PDF/A via OCRmyPDF (if available)
  "languages": ["deu","eng"], // OCR languages
  "raw": false }              // zip only: also include the untouched raw camera shots (raw/ folder)
```

ZIP contains the processed pages as stored (`0001.jpg` … JPEG for color/gray/original, PNG for
b&w — no recompression), plus `book.json` (project + page metadata) and, with `raw`, the raw shots.

Response `202 {"job": "<id>"}`. Progress via `export` events.
`GET /api/exports/{job}` returns the same object as the event; `GET /api/exports/{job}/download`
returns the file (`Content-Disposition: attachment`).

## Device & settings

| Method | Path | Body | Response |
|---|---|---|---|
| POST | `/api/device/focus` | | `{"position": 41}` — runs the scanner's autofocus and waits until it settles |
| POST | `/api/device/calibrate` | | Status. Takes a flat-field shot of the **empty** mat (used for lighting correction). |
| DELETE | `/api/device/calibrate` | | Status. Removes the calibration. |
| GET | `/api/settings` | | Settings |
| PUT | `/api/settings` | Settings (partial allowed) | Settings |

```jsonc
// Settings
{
  "auto_capture": false,         // capture automatically when the page is still after a page turn
  "auto_sensitivity": 0.5,       // 0..1, higher = triggers on smaller movements
  "settle_ms": 250,              // after a trigger, wait this long for a still frame (pedal shake)
  "default_profile": { /* Profile for new projects */ }
}
```

## Files

`GET /files/{project}/{raw|pages|thumbs}/{file}` — static files from the data directory.
Raw shots are the untouched camera JPEGs (the archival master).

## Worker contract (internal)

`foliod` runs the Python worker (`worker/folio_worker.py`) as a short-lived subprocess per job.
It talks JSON over stdout; stderr is logged. Exit code `0` = success.

```text
folio_worker.py capabilities
  -> {"version": "0.1.0", "opencv": true, "ocr": true, "ocr_languages": ["deu","eng"], "img2pdf": true}

folio_worker.py process --input raw.jpg --output-dir DIR --name PAGEID
                        --profile '<Profile JSON>' [--flatfield calib.jpg]
                        [--corners '<[[x,y]x4] JSON>'] [--side left|right] [--rotation 90]
  -> {"pages": [{"side": null|"left"|"right", "image": "DIR/PAGEID.jpg", "thumb": "DIR/PAGEID.thumb.jpg",
                 "width": 2480, "height": 3508, "corners": [[x,y]x4], "sharpness": 5850.0, "blur": 0.12}],
      "layout_hint": null | "single" | "spread"}
     With layout "spread" and no --side, two pages are returned (left, right) and named
     PAGEID-left / PAGEID-right. With --side only that half is produced.
     "sharpness" = variance of the Laplacian of the grayscale raw at half resolution, measured
     inside this page's region of the raw (whole frame if no outline). Higher = sharper. Depends
     on content: on the phone-book test scan text pages reach 5000-11000, photo-heavy pages
     1100-2500, a motion-blurred shot is below 100.
     "blur" = 0 (sharp) .. 1 (very blurry), from fine vs. coarse edges in inked tiles; null on
     blank pages. The daemon flags a page as blurry at >= 0.7.
     "layout_hint" = the shot looks like the other layout ("single" in spread mode: upright
     portrait page without a fold; "spread" in single mode: landscape with a central fold).

folio_worker.py export-pdf --list pages.json --output out.pdf [--ocr --languages deu+eng] [--title T]
  pages.json = ["/abs/path/page1.jpg", ...]
  -> streams lines {"progress": 0.42} … and finally {"done": true, "output": "out.pdf"}
```
