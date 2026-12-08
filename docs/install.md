# Installation

## Debian / Ubuntu (recommended)

```sh
sudo ./packaging/install.sh            # or --no-ocr to skip OCR (~200 MB less)
```

The script installs:

| What | Where |
|---|---|
| `foliod` binary + `worker/` | `/opt/folio` |
| Python packages (`python3-opencv`, `python3-numpy`, `python3-img2pdf`, `ocrmypdf`, `tesseract-ocr-deu/eng`) | system |
| systemd service `foliod` (user `folio`, group `video`, hardened) | `/etc/systemd/system/foliod.service` |
| options | `/etc/default/foliod` |
| udev rule (scanner access for the `video` group and the logged-in user) | `/etc/udev/rules.d/70-folio.rules` |
| scans and settings | `/var/lib/folio` |

From a source checkout the script always builds first (`make build` as the user who ran sudo;
needs make, Rust and Node.js 22+); a release tarball contains a ready-built binary. After starting
the service it checks that it stays up and answers on its port, and prints the version.
Then open `http://<machine>:8470`.

A data dir outside `/var/lib/folio` (`FOLIO_DATA_DIR` in `/etc/default/foliod`) also needs a
systemd drop-in, because the service may only write to `/var/lib/folio`: `sudo systemctl edit
foliod`, add `[Service]` and `ReadWritePaths=/srv/scans`.

```sh
systemctl status foliod
journalctl -u foliod -f          # logs
sudo ./packaging/install.sh --uninstall   # keeps /var/lib/folio, /etc/default/foliod, user folio
```

More OCR languages: `sudo apt install tesseract-ocr-fra tesseract-ocr-ita …`. They show up in the
export dialog after `systemctl restart foliod`.

## Other distributions

You need:

- the `foliod` binary (release tarball, or build it, see below),
- Python 3.10+ with `opencv`, `numpy`, `img2pdf` (distribution packages or
  `pip install -r worker/requirements.txt` in a venv),
- optional `ocrmypdf` + `tesseract` with language data.

| Distribution | Packages |
|---|---|
| Fedora | `python3-opencv python3-numpy python3-img2pdf ocrmypdf tesseract-langpack-deu` |
| Arch | `python-opencv python-numpy python-img2pdf ocrmypdf tesseract-data-deu tesseract-data-eng` |

Copy `foliod` and `worker/` into one directory (e.g. `/opt/folio`) and install the systemd unit and
udev rule from `packaging/` by hand. With a venv set `FOLIO_PYTHON=/opt/folio/venv/bin/python`.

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
| `--python` | `FOLIO_PYTHON` | `python3` | |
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
| Pages fail with "worker unavailable" | `python3 /opt/folio/worker/folio_worker.py capabilities` |
| OCR export fails: "Ghostscript rasterizing failed" / "Disk quota exceeded" | `/var/tmp` must be writable with a few GB free (see docs/processing.md → temp files) |
| No OCR option in export | `which ocrmypdf tesseract`; restart the service after installing |
| Low frame rate | use a USB 2.0 high-speed port directly on the machine, not a passive hub |
| "Read-only file system" with a custom `FOLIO_DATA_DIR` | the service may only write to `/var/lib/folio` (`ProtectSystem=strict`). Allow your dir with a drop-in: `sudo systemctl edit foliod`, add `[Service]` and `ReadWritePaths=/srv/scans`, then `sudo systemctl restart foliod` (the folio user needs write access there too) |
| Service does not start | `journalctl -u foliod -n 30`; the installer prints this too when the start check fails |
