"""The `capabilities` command: report honestly what this machine can do."""

from __future__ import annotations

import shutil
import subprocess

from . import VERSION


def _importable(name: str) -> bool:
    try:
        __import__(name)
        return True
    except Exception:
        return False


def ocr_languages() -> list[str]:
    exe = shutil.which("tesseract")
    if not exe:
        return []
    try:
        out = subprocess.run([exe, "--list-langs"], capture_output=True, text=True, timeout=20)
    except Exception:
        return []
    langs = []
    for line in (out.stdout + "\n" + out.stderr).splitlines():
        line = line.strip()
        if not line or " " in line or line.endswith(":") or line == "osd":
            continue
        langs.append(line)
    return sorted(set(langs))


def ocr_available() -> bool:
    return bool(shutil.which("ocrmypdf")) and bool(shutil.which("tesseract"))


def capabilities() -> dict:
    return {
        "version": VERSION,
        "opencv": _importable("cv2"),
        "ocr": ocr_available(),
        "ocr_languages": ocr_languages(),
        "img2pdf": _importable("img2pdf"),
    }
