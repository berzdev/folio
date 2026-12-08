"""folio image processing worker.

Turns raw camera shots of documents and books into clean pages, and pages into PDFs.
The command line entry point is ``folio_worker.py``; see docs/api.md (worker contract)
and docs/processing.md.
"""

VERSION = "0.1.0"

# The CZUR Shine Ultra Pro sees roughly an A3-landscape field (about 420 mm) across the
# 4608 px sensor width: 4608 px / (420 mm / 25.4) ~= 279 dpi. Perspective correction keeps
# the native scale, so this is a good estimate for every page it produces.
DEFAULT_DPI = 279
