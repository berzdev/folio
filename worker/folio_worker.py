#!/usr/bin/env python3
"""folio worker: image processing for foliod.

Contract (see docs/api.md, "Worker contract"):
  folio_worker.py capabilities
  folio_worker.py process --input RAW --output-dir DIR --name ID --profile JSON
                          [--flatfield CALIB] [--corners JSON] [--side left|right] [--rotation DEG]
  folio_worker.py export-pdf --list PAGES.json --output OUT.pdf [--ocr --languages deu+eng] [--title T]

JSON results go to stdout, logs to stderr.
Exit codes: 0 ok, 1 error (bad input / processing failed), 2 missing dependency.
"""

import argparse
import json
import os
import sys

# Run with `python3 -I` (isolated): the script directory is not on sys.path then, so add our
# own package directory explicitly (and only that).
sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))


def _json_arg(value: str, what: str):
    try:
        return json.loads(value)
    except json.JSONDecodeError as e:
        raise SystemExit(_fail(f"invalid JSON for {what}: {e}", 1))


def _fail(msg: str, code: int) -> int:
    print(json.dumps({"error": msg}), flush=True)
    print(f"[folio-worker] error: {msg}", file=sys.stderr, flush=True)
    return code


class _ArgParser(argparse.ArgumentParser):
    """Usage errors follow the contract too: {"error"} on stdout, exit 1 (2 = missing dependency)."""

    def error(self, message):
        raise SystemExit(_fail(f"{self.prog}: {message}", 1))


def main(argv=None) -> int:
    ap = _ArgParser(prog="folio_worker.py", description="folio image processing worker")
    sub = ap.add_subparsers(dest="cmd", required=True)

    sub.add_parser("capabilities", help="report available features")

    p = sub.add_parser("process", help="turn a raw shot into page(s)")
    p.add_argument("--input", required=True)
    p.add_argument("--output-dir", required=True)
    p.add_argument("--name", required=True)
    p.add_argument("--profile", default="{}")
    p.add_argument("--flatfield")
    p.add_argument("--corners")
    p.add_argument("--side", choices=["left", "right"])
    p.add_argument("--rotation", type=int, default=0)
    p.add_argument("--dpi", type=int, default=None, help="override the DPI written to the page (default 279)")

    e = sub.add_parser("export-pdf", help="assemble pages into a PDF")
    e.add_argument("--list", required=True)
    e.add_argument("--output", required=True)
    e.add_argument("--ocr", action="store_true")
    e.add_argument("--languages", default="deu+eng")
    e.add_argument("--title")

    args = ap.parse_args(argv)

    if args.cmd == "process":  # export-pdf checks its own dependencies (img2pdf, OCR tools)
        try:
            import cv2  # noqa: F401
            import numpy  # noqa: F401
        except Exception as ex:
            return _fail(f"OpenCV/numpy not available: {ex}", 2)

    if args.cmd == "capabilities":
        from folio.caps import capabilities

        print(json.dumps(capabilities()), flush=True)
        return 0

    if args.cmd == "process":
        from folio import DEFAULT_DPI
        from folio.pipeline import process

        profile = _json_arg(args.profile, "--profile") if args.profile else {}
        corners = _json_arg(args.corners, "--corners") if args.corners else None
        try:
            res = process(
                args.input,
                args.output_dir,
                args.name,
                profile=profile,
                flatfield_path=args.flatfield,
                corners=corners,
                side=args.side,
                rotation=args.rotation,
                dpi=args.dpi or DEFAULT_DPI,
            )
        except Exception as ex:
            return _fail(f"processing failed: {ex}", 1)
        print(json.dumps(res), flush=True)
        return 0

    if args.cmd == "export-pdf":
        from folio.export import MissingDependency, emit, export_pdf

        try:
            res = export_pdf(args.list, args.output, ocr=args.ocr, languages=args.languages, title=args.title)
        except MissingDependency as ex:
            return _fail(str(ex), 2)
        except Exception as ex:
            return _fail(f"export failed: {ex}", 1)
        emit(res)
        return 0

    return _fail(f"unknown command {args.cmd}", 1)


if __name__ == "__main__":
    sys.exit(main())
