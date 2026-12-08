# Contributing

Thanks for helping! Bug reports, captures of other scanner models and pull requests are all welcome.

## Layout

```
crates/foliod/   Rust daemon (camera, storage, jobs, HTTP API)    → docs/architecture.md
worker/          Python image processing (OpenCV, PDF, OCR)       → docs/processing.md
web/             Svelte 5 web UI (+ mock daemon in web/mock/)     → docs/web.md
docs/            API contract, protocol and device docs
packaging/       installer, systemd unit, udev rule
tools/           protocol probes (czur_xu.py, usbparse.py)
captures/        USB captures used to document the protocol
```

`docs/api.md` is the contract between all three parts. Change it first, then the code.

## Working on…

- **The web UI**: no hardware needed. `npm --prefix web ci`, then `npm --prefix web run mock` and
  `npm --prefix web run dev` (hot reload on :5173). `curl -X POST localhost:8470/mock/pedal`
  simulates the pedal.
- **Image processing**: `cd worker && python3 -m venv .venv && .venv/bin/pip install -r requirements.txt pytest pypdf`,
  then `.venv/bin/python -m pytest`. Run a single shot with
  `python3 worker/folio_worker.py process --input shot.jpg --output-dir out --name p1 --profile '{"color":"color","layout":"single","crop":true,"deskew":true,"flatfield":false}'`.
  Tests use generated images only, so please don't commit large photos.
- **The daemon**: `make dev` with a scanner attached. `RUST_LOG=foliod=debug` shows pedal and
  worker details.
- **A new scanner**: see [docs/devices](docs/devices/README.md).

## Before you open a PR

```sh
make lint   # cargo fmt --check, clippy -D warnings
make test   # cargo test, pytest, svelte-check
```

Keep it simple: folio aims to do one thing well. Before you add a large feature, please open an
issue to discuss it first.

New dependencies must have a license compatible with Apache-2.0 (MIT, Apache-2.0, BSD, ISC,
Zlib, …). Copyleft code (GPL, AGPL, LGPL) must not be compiled into `foliod` or the web bundle;
the worker may call such programs as separate processes, like it calls Ghostscript.
`tools/third_party_licenses.py` lists what the binary contains.

By contributing you agree that your contribution is licensed under Apache-2.0 (section 5 of the
license).

## Privacy

Scans and USB captures can contain personal data: book contents, serial numbers, host names. Strip
them before attaching anything to an issue.
