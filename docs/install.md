# Installation

## One-liner (recommended)

```sh
curl -fsSL https://raw.githubusercontent.com/berzdev/folio/main/packaging/get.sh | sh
```

[`packaging/get.sh`](../packaging/get.sh) picks the release tarball for your architecture
(x86_64 or aarch64), checks it against the release's `SHA256SUMS` and runs the bundled
`packaging/install.sh` with sudo. Options after `sh -s --` are passed on:

```sh
curl -fsSL …/get.sh | sh -s -- --no-ocr              # without OCR (~200 MB less)
curl -fsSL …/get.sh | sh -s -- --version v0.1.0      # a specific release
curl -fsSL …/get.sh | sh -s -- --uninstall [--purge]
```

You can also download a tarball from the [releases](https://github.com/berzdev/folio/releases)
yourself and run the installer from it:

```sh
sha256sum -c --ignore-missing SHA256SUMS
tar -xzf folio-<version>-linux-$(uname -m).tar.gz
sudo ./folio/packaging/install.sh
```

The binaries need glibc 2.35 or newer: Ubuntu 22.04, Debian 12, Raspberry Pi OS bookworm (64-bit),
Fedora 36 and newer. 32-bit ARM is not supported.

## What the installer does

`packaging/install.sh` is non-interactive and idempotent: running it again upgrades in place.

1. Installs system packages with apt (Debian, Ubuntu, Raspberry Pi OS), dnf (Fedora) or pacman
   (Arch): Python 3.10+ with venv, and for OCR `ocrmypdf`, `ghostscript` and Tesseract with the
   German, English and orientation data.
2. Creates the system user `folio` (group `video`) and `/var/lib/folio`.
3. Copies `foliod`, `worker/` and `packaging/` to `/opt/folio` and creates the worker's venv in
   `/opt/folio/venv` with OpenCV, numpy and img2pdf from PyPI (`worker/requirements.txt`).
   `foliod` uses this venv automatically. It then runs the worker once as a self-test.
4. Installs the udev rule and the systemd service, enables and starts it, waits until it answers
   on its port and prints the URL.

| What | Where |
|---|---|
| `foliod` binary, `worker/`, `packaging/` | `/opt/folio` |
| Python packages for the worker (OpenCV, numpy, img2pdf) | `/opt/folio/venv` |
| OCR programs (`ocrmypdf`, `tesseract`, `gs`) | system packages |
| systemd service `foliod` (user `folio`, group `video`, hardened) | `/etc/systemd/system/foliod.service` |
| options (kept on upgrade) | `/etc/default/foliod` |
| udev rule (scanner access for the `video` group and the logged-in user) | `/etc/udev/rules.d/70-folio.rules` |
| scans and settings (kept on upgrade and uninstall) | `/var/lib/folio` |

| Option | |
|---|---|
| `--no-ocr` | skip OCRmyPDF, Tesseract and Ghostscript |
| `--skip-deps` | don't use the package manager; install Python 3.10+ (with venv) and the OCR programs yourself |
| `--no-start` | install, but don't enable or start the service |
| `--uninstall` | remove program, service and udev rule; keeps scans, settings and the user |
| `--uninstall --purge` | also delete `/var/lib/folio` (your scans!), `/etc/default/foliod` and the user |

From a source checkout the script always builds first (`make build` as the user who ran sudo;
needs make, Rust and Node.js 22+).

Without a running systemd (containers, chroots) the installer sets everything up but does not
start the service; it prints the command to start `foliod` by hand instead.

A data dir outside `/var/lib/folio` (`FOLIO_DATA_DIR` in `/etc/default/foliod`) also needs a
systemd drop-in, because the service may only write to `/var/lib/folio`: `sudo systemctl edit
foliod`, add `[Service]` and `ReadWritePaths=/srv/scans`.

```sh
systemctl status foliod
journalctl -u foliod -f                           # logs
sudo /opt/folio/packaging/install.sh --uninstall  # keeps /var/lib/folio, /etc/default/foliod, user folio
```

More OCR languages: `sudo apt install tesseract-ocr-fra tesseract-ocr-ita …` (Fedora:
`tesseract-langpack-fra`, Arch: `tesseract-data-fra`). They show up in the export dialog after
`systemctl restart foliod`.

## Other distributions

You need:

- the `foliod` binary (release tarball, or build it, see below),
- Python 3.10+ with `opencv`, `numpy`, `img2pdf` (a venv with
  `pip install -r worker/requirements.txt`, or distribution packages),
- optional `ocrmypdf` + `tesseract` with language data (including `osd`) + `ghostscript`.

Install the OCR programs with your package manager, then run `sudo ./folio/packaging/install.sh --skip-deps`.
It does everything else. Or set it up by hand: copy `foliod` and `worker/` into one directory
(e.g. `/opt/folio`), put a venv with the worker's packages next to them as `venv/` (or set
`FOLIO_PYTHON`) and install the systemd unit and udev rule from `packaging/`.

## Run without installing

```sh
./foliod --data-dir ~/scans --worker ./worker/folio_worker.py
```

The user needs read/write access to `/dev/videoN` (group `video`, or the udev rule).

## Options

Every option is also available as an environment variable (systemd: `/etc/default/foliod`).

| Option | Env | Default | |
|---|---|---|---|
| `--listen` | `FOLIO_LISTEN` | `0.0.0.0:8470` | use `127.0.0.1:8470` to allow only local access |
| `--data-dir` | `FOLIO_DATA_DIR` | `~/.local/share/folio` | |
| `--worker` | `FOLIO_WORKER` | `worker/folio_worker.py` next to the binary | |
| `--python` | `FOLIO_PYTHON` | `venv/bin/python` next to the binary, else `python3` | |
| `--device` | `FOLIO_DEVICE` | auto-detect | pin a node, required for generic UVC cameras |
| `--jobs` | `FOLIO_JOBS` | `2` | parallel processing jobs |
| `--allow-host` | `FOLIO_ALLOW_HOST` | | extra host names for the web UI, comma-separated (see Security) |
| | `RUST_LOG` | `info` | e.g. `info,foliod=debug` |

## Security

folio has **no authentication**: anyone who can reach the port can scan and download projects.
Run it on a trusted network, bind it to `127.0.0.1`, or put a reverse proxy with authentication
(Caddy, nginx, Tailscale) in front of it.

Your own browser can reach the port too, and with it every web page you open. foliod defends
against that:

* **DNS rebinding**: it only answers requests whose `Host` is an IP address, `localhost`, this
  machine's hostname (also `<hostname>.local` / `.lan`) or a name from `--allow-host`. Behind a
  reverse proxy or with a Tailscale/DNS name, add that name, e.g.
  `--allow-host scanner.example.org,scanbox.tail1234.ts.net`. Otherwise you get
  *403 unknown host name*.
* **Cross-site requests**: requests that change something (`POST`/`PUT`/`PATCH`/`DELETE`) are
  rejected when the browser sends an `Origin` that is not one of these hosts. Scripts and `curl`
  send no `Origin` and are not affected.

## Build from source

```sh
# Rust stable, Node 22+
make build            # web UI → web/dist, then cargo build --release (embeds the UI)
make release          # dist/folio-<version>-linux-<arch>.tar.gz
```

`cargo build` without a built UI still works and serves a placeholder page explaining how to
build it.

## Troubleshooting

| Symptom | Check |
|---|---|
| "No scanner" | `lsusb` shows `1e4f:1309`? `ls -l /dev/video*`: does the service user have access? `journalctl -u foliod` |
| Device busy | another program (browser tab with a camera, cheese, OBS) holds the camera: `fuser -v /dev/video*` |
| Pages fail with "worker unavailable" | `/opt/folio/venv/bin/python /opt/folio/worker/folio_worker.py capabilities`; re-run the installer to repair the venv |
| OCR export fails: "Ghostscript rasterizing failed" / "Disk quota exceeded" | `/var/tmp` must be writable with a few GB free (see docs/processing.md → temp files) |
| No OCR option in export | `which ocrmypdf tesseract`; restart the service after installing |
| Low frame rate | use a USB 2.0 high-speed port directly on the machine, not a passive hub |
| "Read-only file system" with a custom `FOLIO_DATA_DIR` | the service may only write to `/var/lib/folio` (`ProtectSystem=strict`). Allow your dir with a drop-in: `sudo systemctl edit foliod`, add `[Service]` and `ReadWritePaths=/srv/scans`, then `sudo systemctl restart foliod` (the folio user needs write access there too) |
| Service does not start | `journalctl -u foliod -n 30`; the installer prints this too when the start check fails |
| `foliod: ... GLIBC_2.35 not found` | the distribution is too old for the release binary: build from source |
| pip fails during install | the worker's venv is filled from pypi.org, so the machine needs internet access while installing |
