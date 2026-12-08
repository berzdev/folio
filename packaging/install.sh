#!/usr/bin/env bash
# folio installer: Debian, Ubuntu, Raspberry Pi OS, Fedora, Arch (x86_64 and aarch64).
#
#   sudo ./packaging/install.sh               install or upgrade, start the service
#   sudo ./packaging/install.sh --no-ocr      skip OCR (OCRmyPDF, Tesseract, Ghostscript: ~200 MB less)
#   sudo ./packaging/install.sh --skip-deps   don't touch the package manager (install deps yourself)
#   sudo ./packaging/install.sh --no-start    install, but don't enable or start the service
#   sudo ./packaging/install.sh --uninstall   remove program + service, keep scans and settings
#   sudo ./packaging/install.sh --uninstall --purge   also delete scans, settings and user 'folio'
#
# Works from a release tarball (foliod binary next to worker/) or from a source checkout
# (always builds the web UI and the daemon first, as the invoking user; needs cargo + npm).
# Re-running it upgrades in place; /var/lib/folio (scans) and /etc/default/foliod are kept.
set -euo pipefail

PREFIX=/opt/folio
DATA=/var/lib/folio
ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
OCR=1 DEPS=1 START=1 UNINSTALL=0 PURGE=0
for a in "$@"; do
  case "$a" in
    --no-ocr) OCR=0 ;;
    --skip-deps) DEPS=0 ;;
    --no-start) START=0 ;;
    --uninstall) UNINSTALL=1 ;;
    --purge) PURGE=1 ;;
    -h|--help) sed -n '2,13p' "$0"; exit 0 ;;
    *) echo "unknown option: $a (see --help)" >&2; exit 2 ;;
  esac
done

say() { printf '\033[1;34m==>\033[0m %s\n' "$*"; }
die() { printf '\033[1;31merror:\033[0m %s\n' "$*" >&2; exit 1; }
[ "$(id -u)" -eq 0 ] || die "please run with sudo"
[ "$(uname -s)" = Linux ] || die "folio runs on Linux only"
# systemd is the init system and running (not the case in containers and chroots)
HAVE_SYSTEMD=0
[ -d /run/systemd/system ] && command -v systemctl >/dev/null && HAVE_SYSTEMD=1
udev_reload() { command -v udevadm >/dev/null && udevadm control --reload 2>/dev/null && udevadm trigger --subsystem-match=video4linux 2>/dev/null; return 0; }

if [ "$UNINSTALL" -eq 1 ]; then
  if [ "$HAVE_SYSTEMD" -eq 1 ]; then systemctl disable --now foliod 2>/dev/null || true; fi
  rm -f /etc/systemd/system/foliod.service /etc/udev/rules.d/70-folio.rules
  rm -rf "$PREFIX"
  if [ "$HAVE_SYSTEMD" -eq 1 ]; then systemctl daemon-reload; fi
  udev_reload
  if [ "$PURGE" -eq 1 ]; then
    rm -rf "$DATA" /etc/default/foliod
    if id folio >/dev/null 2>&1; then userdel folio 2>/dev/null || true; fi
    say "removed folio completely, including all scans in $DATA"
  else
    say "removed program and service. Kept (remove manually, or re-run with --uninstall --purge):"
    echo "    $DATA      your scans!     sudo rm -rf $DATA"
    echo "    /etc/default/foliod settings        sudo rm /etc/default/foliod"
    echo "    user 'folio'                        sudo userdel folio"
  fi
  exit 0
fi

[ "$ROOT" != "$PREFIX" ] || die "run the installer from a release tarball or a source checkout, not from $PREFIX"

# --- binary -----------------------------------------------------------------------------------
if [ -f "$ROOT/Cargo.toml" ]; then
  # source checkout: always build, so a stale target/release/foliod is never installed
  BUILD_USER="${SUDO_USER:-root}"
  command -v sudo >/dev/null || die "building from source needs sudo; or use a release tarball"
  for tool in make cargo npm; do
    if ! sudo -u "$BUILD_USER" -H bash -lc "command -v $tool" >/dev/null; then
      echo "'$tool' not found for user $BUILD_USER. Install make, Rust (https://rustup.rs) and Node.js 22+," >&2
      die "or use a release tarball, which contains a ready-built foliod."
    fi
  done
  say "building from source as $BUILD_USER (make build)"
  # a login shell, so rustup's ~/.cargo/bin is on PATH (sudo resets it); $ROOT is passed as $1
  sudo -u "$BUILD_USER" -H bash -lc 'make -C "$1" build' folio-build "$ROOT"
  BIN="${CARGO_TARGET_DIR:-$ROOT/target}/release/foliod"
elif [ -x "$ROOT/foliod" ]; then
  BIN="$ROOT/foliod"
else
  die "no foliod binary in $ROOT (expected a release tarball or a source checkout)"
fi
"$BIN" --version >/dev/null 2>&1 || die "$BIN does not run on this machine (wrong architecture or too old glibc?)"

# --- system packages ----------------------------------------------------------------------------
# The worker's Python packages (OpenCV, numpy, img2pdf) go into a venv below, so the distribution
# only provides Python itself and the OCR programs, which the worker calls as processes.
if [ "$DEPS" -eq 1 ]; then
  say "installing system packages"
  if command -v apt-get >/dev/null; then
    PKGS="ca-certificates curl python3 python3-venv"
    [ "$OCR" -eq 1 ] && PKGS="$PKGS ocrmypdf ghostscript tesseract-ocr tesseract-ocr-deu tesseract-ocr-eng"
    export DEBIAN_FRONTEND=noninteractive
    apt-get update -qq
    # shellcheck disable=SC2086
    apt-get install -y -qq --no-install-recommends $PKGS
  elif command -v dnf >/dev/null; then
    PKGS="ca-certificates curl python3 shadow-utils util-linux findutils"
    [ "$OCR" -eq 1 ] && PKGS="$PKGS ocrmypdf ghostscript tesseract tesseract-osd tesseract-langpack-deu tesseract-langpack-eng"
    # shellcheck disable=SC2086
    dnf install -y -q --setopt=install_weak_deps=False $PKGS
  elif command -v pacman >/dev/null; then
    PKGS="ca-certificates curl python util-linux"
    [ "$OCR" -eq 1 ] && PKGS="$PKGS ocrmypdf ghostscript tesseract tesseract-data-osd tesseract-data-deu tesseract-data-eng"
    # shellcheck disable=SC2086
    pacman -S --needed --noconfirm $PKGS || die "pacman failed; run 'pacman -Syu' first, then re-run the installer"
  else
    die "no apt-get, dnf or pacman found. Install python3 (3.10+, with venv)$([ "$OCR" -eq 1 ] && echo ", ocrmypdf, tesseract (+ language data) and ghostscript") yourself, then re-run with --skip-deps"
  fi
fi

command -v python3 >/dev/null || die "python3 not found"
python3 -c 'import sys; sys.exit(sys.version_info < (3, 10))' || die "the worker needs Python 3.10 or newer"

# --- files ------------------------------------------------------------------------------------
say "installing to $PREFIX"
getent group video >/dev/null || groupadd --system video
if ! id folio >/dev/null 2>&1; then
  NOLOGIN="$(command -v nologin || echo /usr/sbin/nologin)"
  useradd --system --user-group --home-dir "$DATA" --no-create-home --shell "$NOLOGIN" --groups video folio
fi
install -d -o folio -g folio -m 0750 "$DATA"

if [ "$HAVE_SYSTEMD" -eq 1 ]; then systemctl stop foliod 2>/dev/null || true; fi
install -d "$PREFIX"
install -m 0755 "$BIN" "$PREFIX/foliod"
rm -rf "$PREFIX/worker" "$PREFIX/packaging"
cp -r "$ROOT/worker" "$PREFIX/worker"
rm -rf "$PREFIX/worker/.venv" "$PREFIX/worker/tests" "$PREFIX/worker/.pytest_cache"
find "$PREFIX/worker" -name __pycache__ -prune -exec rm -rf {} +
# kept for `sudo /opt/folio/packaging/install.sh --uninstall`
cp -r "$ROOT/packaging" "$PREFIX/packaging"
chmod -R u=rwX,go=rX "$PREFIX/worker" "$PREFIX/packaging"

# --- worker venv: OpenCV, numpy, img2pdf from PyPI (wheels for x86_64 and aarch64) ---------------
VENV="$PREFIX/venv"
if [ -x "$VENV/bin/python" ] && ! "$VENV/bin/python" -c 'import sys' >/dev/null 2>&1; then
  rm -rf "$VENV"   # broken, e.g. by a distribution upgrade that replaced the Python version
fi
if [ ! -x "$VENV/bin/python" ]; then
  say "creating the worker's Python environment in $VENV"
  python3 -m venv "$VENV" || die "python3 -m venv failed (Debian/Ubuntu: apt install python3-venv)"
fi
say "installing the worker's Python packages (OpenCV, numpy, img2pdf)"
"$VENV/bin/python" -m pip install --quiet --disable-pip-version-check --no-cache-dir \
  -r "$PREFIX/worker/requirements.txt" || die "pip install failed (no internet access to pypi.org?)"
# precompiled once, as the service can't write to /opt/folio
"$VENV/bin/python" -m compileall -q "$PREFIX/worker" >/dev/null || true
CAPS="$(runuser -u folio -- "$VENV/bin/python" -I "$PREFIX/worker/folio_worker.py" capabilities 2>&1)" \
  || die "the worker does not run: $CAPS"

# --- udev + systemd -----------------------------------------------------------------------------
install -D -m 0644 "$ROOT/packaging/udev/70-folio.rules" /etc/udev/rules.d/70-folio.rules
udev_reload
install -D -m 0644 "$ROOT/packaging/systemd/foliod.service" /etc/systemd/system/foliod.service
[ -f /etc/default/foliod ] || install -D -m 0644 "$ROOT/packaging/foliod.default" /etc/default/foliod

LISTEN="$(sed -n 's/^FOLIO_LISTEN=//p' /etc/default/foliod 2>/dev/null | tail -n 1 | tr -d "\"'" || true)"
LISTEN="${LISTEN:-0.0.0.0:8470}"
PORT="${LISTEN##*:}"
case "$LISTEN" in
  0.0.0.0:*|\[::\]:*) ADDR="127.0.0.1:$PORT"; LAN=1 ;;
  *) ADDR="$LISTEN"; LAN=0 ;;
esac
VERSION="$("$PREFIX/foliod" --version 2>/dev/null | awk '{print $NF}')"

if [ "$HAVE_SYSTEMD" -eq 0 ] || [ "$START" -eq 0 ]; then
  if [ "$HAVE_SYSTEMD" -eq 1 ]; then systemctl daemon-reload; fi
  say "folio $VERSION installed, not started$([ "$HAVE_SYSTEMD" -eq 0 ] && echo " (systemd is not running here)")"
  if [ "$HAVE_SYSTEMD" -eq 1 ]; then
    echo "    start it with:  sudo systemctl enable --now foliod"
  else
    echo "    start it with:  sudo runuser -u folio -- $PREFIX/foliod --data-dir $DATA"
  fi
  echo "    worker: $CAPS"
  exit 0
fi

systemctl daemon-reload
systemctl enable --quiet foliod
systemctl restart foliod

# up = the service stays active (>= 3 s, it restarts on crashes) and the HTTP port answers
up=0
for i in $(seq 15); do
  sleep 1
  systemctl is-active --quiet foliod || break
  [ "$i" -ge 3 ] || continue
  if ! command -v curl >/dev/null || curl -fsS -o /dev/null "http://$ADDR/api/status"; then up=1; break; fi
done
if [ "$up" -ne 1 ]; then
  echo "foliod did not start properly (service not active or http://$ADDR not answering). Last log lines:" >&2
  journalctl -u foliod -n 30 --no-pager >&2 || true
  exit 1
fi

# the address other machines reach this one at: source address of the default route
# (ip and hostname may be missing on minimal systems: never fail here, the service is up)
IP=""
if command -v ip >/dev/null; then
  IP="$(ip -4 route get 1.1.1.1 2>/dev/null | sed -n 's/.* src \([0-9.]*\).*/\1/p' | head -n 1 || true)"
fi
if [ -z "$IP" ] && command -v hostname >/dev/null; then
  IP="$(hostname -I 2>/dev/null | awk '{print $1}' || true)"
fi
[ "$LAN" -eq 1 ] || IP="${ADDR%:*}"
say "folio $VERSION is running:  http://${IP:-localhost}:$PORT"
echo "    worker: $CAPS"
if [ "$LAN" -eq 1 ]; then
  echo "    note: the web UI has no login and is reachable from your LAN (change FOLIO_LISTEN in /etc/default/foliod)"
fi
