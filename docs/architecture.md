# Architecture

folio has three parts with one job each. They talk through narrow, documented interfaces.

| Part | Language | Job | Interface |
|---|---|---|---|
| `foliod` (`crates/foliod`) | Rust | hardware, storage, jobs, HTTP | [HTTP API + SSE](api.md) |
| worker (`worker/`) | Python + OpenCV | image processing, PDF/OCR | [CLI + JSON](api.md#worker-contract-internal), see [processing](processing.md) |
| web UI (`web/`) | Svelte 5 + TypeScript | everything the user sees | the HTTP API; embedded into the binary |

```
            ┌────────────────────────── foliod ───────────────────────────┐
 scanner ──▶│ camera thread ──frames──▶ preview thread ──▶ /api/stream.mjpg│──▶ browsers
 (UVC)   ◀──│  (V4L2 + XU)   ─pedal──▶ app core ──events──▶ /api/events    │
            │                           │   ▲                             │
            │                     store (JSON + files)   axum HTTP API    │
            │                           │                                 │
            │                     job runner ──spawn──▶ python worker     │
            └─────────────────────────────────────────────────────────────┘
```

## Why this split

- **Rust for the long-running part.** It owns the camera and must never die, leak or stall. It is a
  single static-ish binary (~5 MB), uses ~30 MB RAM when idle, and the web UI is compiled into it.
- **Python for image processing.** OpenCV, NumPy, img2pdf and OCRmyPDF are the best tools for the
  job. Each job is a fresh process with a timeout. A crash, a memory spike or a hang affects one
  page, never the daemon or the camera, and processing improvements need no recompilation.
- **A web UI, not a desktop app.** The scanner box can be headless, and you can scan from a
  laptop, tablet or phone. Several clients stay in sync through server-sent events. A desktop
  wrapper (Tauri) can come later without changing anything here.

## foliod modules

| Module | Responsibility |
|---|---|
| `device/profile.rs` | **Device profiles**: everything model-specific as data (USB id, XU GUID, pedal/focus commands, capture size) |
| `device/mod.rs` | platform-neutral camera handle: latest frame (`watch`), device info, events, commands |
| `device/linux.rs` | Linux backend: device discovery via sysfs, V4L2 MJPEG streaming, `UVCIOC_CTRL_QUERY` for vendor commands, hotplug/retry loop |
| `preview.rs` | 1/4-scale DCT decode → preview JPEG + 64×48 motion signal; runs only while someone watches or auto-capture is on |
| `store.rs` | projects on disk, atomic JSON writes, safe ids |
| `worker.rs` | subprocess runner with a concurrency limit (`--jobs`) and timeouts |
| `app.rs` | capture, processing, pedal/auto-capture/status background tasks, export jobs, events |
| `api.rs` | axum routes, MJPEG stream, SSE, static files, embedded web UI |

### Capture path

1. The camera thread streams MJPEG at capture resolution (4608×3456 @ ~7 fps on the CZUR) and
   publishes every complete frame (SOI…EOI checked) into a `watch` channel. No decoding happens.
2. A trigger (pedal, UI, keyboard, auto, API) takes the capture lock, waits `settle_ms` (the book
   stops shaking after a pedal press), then takes the **next** frame that starts after that point.
3. The frame bytes go to `raw/<shot>.jpg` (fsync + rename) **before** anything else happens.
4. Pages (one, or two for a spread) are inserted with state `processing`. The worker runs in the
   background and the page becomes `ready` (or `error`, with the message, retryable).

### Pedal

The camera thread polls the pedal latch every 100 ms between frames, on the same file descriptor
that streams video (see [protocol](protocol/czur-shine-ultra-pro.md#foot-pedal)). The latch means
short taps are never lost. The capture lock prevents double captures.

### Auto-capture

The preview thread computes the mean absolute difference between consecutive 64×48 grayscale
frames. The auto-capture task requires **movement** (a page turn), then **stillness** for 0.7 s,
then fires; it waits at least 1.5 s after any capture. Sensitivity scales the threshold.

### Storage layout

```
<data>/settings.json
<data>/calibration.jpg                 flat-field shot of the empty mat (optional)
<data>/projects/<id>/project.json      metadata + ordered page list
<data>/projects/<id>/raw/<shot>.jpg    untouched camera JPEG
<data>/projects/<id>/pages/<page>.jpg|png
<data>/projects/<id>/thumbs/<page>.jpg
<data>/exports/<job>.pdf|zip           finished exports (temporary)
```

`project.json` is written atomically (temp file + fsync + rename). On startup, pages that were
`processing` when the daemon stopped are re-queued.

## Cross-platform

- **Web UI**: any modern browser on any OS.
- **foliod**: everything except `device/linux.rs` is platform-neutral (tokio, axum). A backend
  implements the same small contract: publish frames, device info and pedal events, and accept
  commands.
  - Windows: Media Foundation for video, `IKsControl` (KSPROPERTY on the XU node) for vendor
    commands, exactly what the vendor software does.
  - macOS: AVFoundation for video, IOKit USB control requests for the XU.
- **worker**: pure Python + OpenCV, runs anywhere.

## Design rules

- Never lose a shot: raw first, everything else is derived and can be rebuilt.
- Never block the camera thread: no decoding, no disk I/O, no locks shared with HTTP handlers.
- Do work only when needed: the preview runs only with viewers or auto-capture.
- Keep it boring: JSON files instead of a database, subprocesses instead of an RPC framework, one
  binary, one port.
