#!/usr/bin/env bash
# folio installer for Debian / Ubuntu (other distros: see docs/install.md).
#
#   sudo ./packaging/install.sh            install or upgrade, start the service
#   sudo ./packaging/install.sh --no-ocr   skip OCR packages (~200 MB less)
#   sudo ./packaging/install.sh --uninstall  remove program + service (keeps your scans)
#
# Works from a release tarball (foliod binary next to worker/) or from a source checkout
# (always builds the web UI and the daemon first, as the invoking user; needs cargo + npm).
set -euo pipefail

PREFIX=/opt/folio
ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
OCR=1
UNINSTALL=0
for a in "$@"; do
  case "$a" in
    --no-ocr) OCR=0 ;;
    --uninstall) UNINSTALL=1 ;;
    -h|--help) sed -n '2,10p' "$0"; exit 0 ;;
    *) echo "unknown option: $a" >&2; exit 2 ;;
  esac
done

[ "$(id -u)" -eq 0 ] || { echo "please run with sudo" >&2; exit 1; }
say() { printf '\033[1;34m==>\033[0m %s\n' "$*"; }

if [ "$UNINSTALL" -eq 1 ]; then
  systemctl disable --now foliod 2>/dev/null || true
  rm -f /etc/systemd/system/foliod.service /etc/udev/rules.d/70-folio.rules
  rm -rf "$PREFIX"
  systemctl daemon-reload; udevadm control --reload || true
  say "removed program and service. Kept (remove manually if you want):"
  echo "    /var/lib/folio      your scans!     sudo rm -rf /var/lib/folio"
  echo "    /etc/default/foliod settings        sudo rm /etc/default/foliod"
  echo "    user 'folio'                        sudo userdel folio"
  exit 0
fi

# --- binary -----------------------------------------------------------------------------
if [ -f "$ROOT/Cargo.toml" ]; then
  # source checkout: always build, so a stale target/release/foliod is never installed
  BUILD_USER="${SUDO_USER:-root}"
  for tool in make cargo npm; do
    if ! sudo -u "$BUILD_USER" -H bash -lc "command -v $tool" >/dev/null; then
      echo "'$tool' not found for user $BUILD_USER. Install make, Rust (https://rustup.rs) and Node.js 22+," >&2
      echo "or use a release tarball, which contains a ready-built foliod." >&2
      exit 1
    fi
  done
  say "building from source as $BUILD_USER (make build)"
  # a login shell, so rustup's ~/.cargo/bin is on PATH (sudo resets it); $ROOT is passed as $1
  sudo -u "$BUILD_USER" -H bash -lc 'make -C "$1" build' folio-build "$ROOT"
  BIN="$ROOT/target/release/foliod"
elif [ -x "$ROOT/foliod" ]; then
  BIN="$ROOT/foliod"
else
  echo "no foliod binary in $ROOT (expected a release tarball or a source checkout)" >&2
  exit 1
fi

# --- dependencies ---------------------------------------------------------------------------
say "installing image-processing dependencies"
PKGS="python3 python3-numpy python3-opencv python3-img2pdf"
[ "$OCR" -eq 1 ] && PKGS="$PKGS ocrmypdf tesseract-ocr-deu tesseract-ocr-eng"
apt-get update -qq
# shellcheck disable=SC2086
DEBIAN_FRONTEND=noninteractive apt-get install -y -qq $PKGS

# --- files ----------------------------------------------------------------------------------
say "installing to $PREFIX"
id folio >/dev/null 2>&1 || useradd --system --home-dir /var/lib/folio --shell /usr/sbin/nologin --groups video folio
install -d "$PREFIX"
systemctl stop foliod 2>/dev/null || true
install -m 0755 "$BIN" "$PREFIX/foliod"
rm -rf "$PREFIX/worker"
cp -r "$ROOT/worker" "$PREFIX/worker"
rm -rf "$PREFIX/worker/.venv" "$PREFIX/worker/tests" "$PREFIX/worker/.pytest_cache"
find "$PREFIX/worker" -name __pycache__ -prune -exec rm -rf {} +

install -m 0644 "$ROOT/packaging/udev/70-folio.rules" /etc/udev/rules.d/70-folio.rules
{ udevadm control --reload && udevadm trigger --subsystem-match=video4linux; } || true
install -m 0644 "$ROOT/packaging/systemd/foliod.service" /etc/systemd/system/foliod.service
[ -f /etc/default/foliod ] || install -m 0644 "$ROOT/packaging/foliod.default" /etc/default/foliod

systemctl daemon-reload
systemctl enable --now foliod

# up = the service stays active (>= 3 s, it restarts on crashes) and the HTTP port answers
LISTEN="$(sed -n 's/^FOLIO_LISTEN=//p' /etc/default/foliod 2>/dev/null | tail -n 1 | tr -d "\"'" || true)"
LISTEN="${LISTEN:-0.0.0.0:8470}"
case "$LISTEN" in
  0.0.0.0:*|\[::\]:*) ADDR="127.0.0.1:${LISTEN##*:}"; LAN=1 ;;
  *) ADDR="$LISTEN"; LAN=0 ;;
esac
up=0
for i in $(seq 10); do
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

IP="$(hostname -I 2>/dev/null | awk '{print $1}')"
say "folio $("$PREFIX/foliod" --version 2>/dev/null | awk '{print $NF}') is running:  http://${IP:-localhost}:${LISTEN##*:}"
[ "$LAN" -eq 1 ] && echo "    note: the web UI has no login and is reachable from your LAN (change FOLIO_LISTEN in /etc/default/foliod)"
# as the service user, isolated: no root-owned __pycache__ in /opt/folio/worker
sudo -u folio python3 -I "$PREFIX/worker/folio_worker.py" capabilities || true
