<div align="center">

# folio

[![CI](https://github.com/berzdev/folio/actions/workflows/ci.yml/badge.svg)](https://github.com/berzdev/folio/actions/workflows/ci.yml)
[![Release](https://img.shields.io/github/v/release/berzdev/folio)](https://github.com/berzdev/folio/releases/latest)
[![License: Apache-2.0](https://img.shields.io/github/license/berzdev/folio)](LICENSE)

**Scan books and documents on Linux with a book scanner, a foot pedal and your browser.**

Live view · capture on pedal, keyboard or automatically after each page turn · automatic crop, deskew and book splitting ·
searchable PDF/A · lossless archive

<img src="docs/images/screenshot-dark.png" alt="folio web UI" width="860">

</div>

---

folio turns a USB book scanner into a scanning station: plug the scanner into any Linux box
(a desktop, a mini PC, a home server) and scan from any device on your network.
Press the pedal, turn the page, press again. Every page comes out
cropped, straightened and split into single pages, ready to become a searchable PDF.

It talks to the hardware directly. There is no vendor SDK, no driver, no online activation, no account and no cloud.

## Why folio

folio works with the CZUR Shine Ultra Pro, a great book scanner whose software only runs on Windows
and macOS. I wanted to use it on Linux, so I worked out its USB protocol and built a modern
scanning app around it.

**Why a web app?** The scanner doesn't have to sit next to the computer you work on. Plug it into
a mini PC, a home server or a Raspberry Pi wherever the books are, and scan from your laptop,
tablet or phone. Or run everything on one PC and open it in the browser there. Several devices
can watch and control the same scanner at once.

## Highlights

- **Instant capture.** The camera streams at full 16 MP all the time, so a pedal press just takes
  the next frame. Expect about 0.3 s from pedal to saved shot, with no mode switch.
- **Foot pedal and hands-free mode.** Captures come from the pedal, the space bar, the shutter button, or
  **auto-capture**: folio sees you turn the page and fires as soon as the book is still.
- **Clean pages automatically.**
  - Detects the page outline and corrects perspective.
  - Deskews, splits a two-page spread into single pages, and evens out the lighting (with an optional flat-field calibration).
  - Color modes: color, gray, B&W (1-bit) and untouched original.
- **Catches mistakes while you scan.**
  - A blurry shot (the book moved) or a page that wasn't turned gets flagged right away,
    with a one-click *re-shoot* or *delete*.
  - Fingers holding the book open are removed from the page margins.
  - A warning appears if scans are stored in RAM (tmpfs) or the disk runs low.
- **Fix anything later.** A four-corner crop editor, rotation, re-shooting a single page in place,
  drag-and-drop reordering. Raw camera shots are never modified, so every page can be reprocessed.
- **Searchable PDF/A** with OCR (Tesseract via OCRmyPDF, any language) and automatic page orientation.
  Or a **ZIP** with the pages, the raw shots and a `book.json` manifest, ready for your own
  e-book or AI pipeline.
- **Works in any browser**: desktop, tablet or phone, dark and light, English and German. Several browsers
  can be connected at once and stay in sync live.
- **Robust and light.**
  - One small Rust binary (~5 MB, ~30 MB RAM).
  - Image processing runs in separate short-lived processes, so a bad page never takes the scanner down.
  - Survives unplugging, restarts and power loss: every shot is on disk before anything else happens.

### Compared with the vendor software

| | Vendor software (Windows/macOS) | folio |
|---|---|---|
| Platforms | Windows, macOS | Linux host, **any device** with a browser as client |
| Activation | online serial check | none, works offline |
| Capture delay | switches to a still mode | next frame of the live stream (~0.3 s) |
| Hands-free | pedal | pedal, keyboard, **automatic on page turn** |
| Re-shoot one page | delete and reorder by hand | one click, replaced in place |
| Originals | processed images | **untouched camera JPEGs kept** + processed pages |
| Output | PDF, images | PDF/A with OCR, ZIP with manifest, open HTTP API |
| Remote / headless | no | yes, it is a web app |

## Supported scanners

| Scanner | Status |
|---|---|
| **CZUR Shine Ultra Pro** (USB `1e4f:1309`, "ET13S") | ✅ full support: 16 MP stream, foot pedal, autofocus, firmware info. See the [protocol](docs/protocol/czur-shine-ultra-pro.md) |
| Other UVC document cameras / webcams | ⚙️ basic: live view and capture without pedal (pin the device with `--device`) |

Adding a model is mostly a data entry plus a short protocol write-up: see
[docs/devices](docs/devices/README.md). Captures of other models are very welcome.

## Install

One line, on Debian, Ubuntu, Raspberry Pi OS, Fedora or Arch (x86_64 or aarch64, e.g. a Raspberry Pi 5):

```sh
curl -fsSL https://raw.githubusercontent.com/berzdev/folio/main/packaging/get.sh | sh
```

It downloads the [latest release](https://github.com/berzdev/folio/releases/latest) for your
machine, checks its SHA-256 and runs the bundled installer with sudo. That installs Python and the
OCR tools (OCRmyPDF, Tesseract German/English, Ghostscript) from your distribution, OpenCV in a
venv, the `foliod` service and a udev rule, starts it and prints the address: open
**http://&lt;machine&gt;:8470**. Run it again to upgrade; your scans stay where they are.
Options go after `sh -s --`, e.g. `curl -fsSL … | sh -s -- --no-ocr` (~200 MB less) or `--uninstall`.

- **Distributions:** Debian 12+, Ubuntu 22.04+, Raspberry Pi OS 64-bit (bookworm+), Fedora, Arch.
  Others work too, with the dependencies installed by hand ([docs/install.md](docs/install.md#other-distributions)).
- **Architectures:** x86_64 and aarch64 (Raspberry Pi 4/5, ARM mini PCs).
- **Where:** program in `/opt/folio`, service `foliod`, scans in `/var/lib/folio`.

**From a release tarball** (what the one-liner does, by hand):

```sh
tar -xzf folio-0.1.0-linux-$(uname -m).tar.gz     # from the releases page, check SHA256SUMS
sudo ./folio/packaging/install.sh                 # --help lists the options
```

**From source** (builds the web UI and the daemon first; needs make, Rust and Node.js 22+):

```sh
git clone https://github.com/berzdev/folio && sudo ./folio/packaging/install.sh
```

> folio has no login: run it on a network you trust (details in [docs/install.md → Security](docs/install.md#security)).

## First scan

Three steps:

1. Click **New project**, choose *Page* or *Book* (two pages per shot).
2. Optional: clear the mat and run **Settings → Calibrate** once for even lighting.
3. Press the pedal for each page and **Export** a PDF when you're done.

Keyboard: `Space` captures, `A` toggles auto-capture, `←/→` and `R` work in the page viewer, `?` shows all shortcuts.

Manual setup, options and troubleshooting: [docs/install.md](docs/install.md).

## How it works

```
 scanner ──USB/UVC──▶ foliod (Rust) ──HTTP/SSE──▶ browser (Svelte)
                       │  ├ camera thread: 16 MP MJPEG stream, pedal polling, autofocus
                       │  ├ preview: 1/4-scale live view + motion detection (only while watched)
                       │  ├ store: projects as JSON + raw shots on disk (atomic writes)
                       │  └ jobs ──spawn──▶ worker (Python/OpenCV): crop, deskew, split, enhance, PDF/OCR
```

Details: [architecture](docs/architecture.md) · [HTTP API](docs/api.md) ·
[image processing](docs/processing.md) · [web UI](docs/web.md) ·
[USB protocol](docs/protocol/czur-shine-ultra-pro.md)

## Development

```sh
make mock    # whole app with a fake scanner, no hardware needed → http://localhost:8470
             # (hot reload: npm --prefix web run mock & npm --prefix web run dev → :5173)
make dev     # daemon against a real scanner, data in ./data
make test    # Rust + worker + web checks
make release # tarball in dist/
```

Requirements: Rust (stable), Node 22+, Python 3.10+ with OpenCV. See [CONTRIBUTING.md](CONTRIBUTING.md).

## Roadmap

- Curved-page dewarping near the gutter
- Windows (Media Foundation) and macOS (AVFoundation) camera backends: the daemon is already
  platform-neutral apart from the camera module
- Optional desktop wrapper (Tauri) for single-machine use
- More scanner models

## License

Copyright 2026 Paul Berz. Licensed under [Apache-2.0](LICENSE).

Release tarballs include `THIRD_PARTY_LICENSES.md` with the licenses of the Rust crates and npm packages compiled into the binary (all permissive: MIT, Apache-2.0, BSD and
similar), generated by `tools/third_party_licenses.py`. The running daemon also serves the web
UI's notices at `/third-party-licenses.txt`. OpenCV, Tesseract, OCRmyPDF and Ghostscript are not
shipped; folio calls the versions installed on the system.

folio is an independent project and not affiliated with or endorsed by CZUR. Product names
are trademarks of their owners and are used only to identify compatible hardware. The USB
protocol was documented for interoperability.
