"""Renders every page of each PDF in /in with both oracles into /out (docs/plan.md §8).

    /out/<name>/mupdf/<dpi>/page-<n>.ppm
    /out/<name>/pdfium/<dpi>/page-<n>.ppm
    /out/<name>/status   one line per oracle: "mupdf ok N pages" or "mupdf failed: ..."

Both write binary PPM (P6, RGB, no alpha, white paper), so comparison needs no image library.
Annotations are drawn by both (PDFium: may_draw_forms; MuPDF draws them by default). A file that
makes an oracle fail or time out is recorded, not fatal: the corpus holds hostile files on purpose.
"""

import os
import subprocess
import sys
import traceback

import pypdfium2 as pdfium

DPIS = [int(d) for d in os.environ.get("ORACLE_DPIS", "72,150").split(",")]
TIMEOUT = int(os.environ.get("ORACLE_TIMEOUT", "120"))


def mupdf(path, out):
    for dpi in DPIS:
        d = os.path.join(out, "mupdf", str(dpi))
        os.makedirs(d, exist_ok=True)
        subprocess.run(
            ["mutool", "draw", "-q", "-r", str(dpi), "-c", "rgb", "-F", "ppm",
             "-o", os.path.join(d, "page-%d.ppm"), path],
            check=True, timeout=TIMEOUT, stdout=subprocess.DEVNULL, stderr=subprocess.PIPE,
        )
    return len(os.listdir(os.path.join(out, "mupdf", str(DPIS[0]))))


def pdfium_render(path, out):
    doc = pdfium.PdfDocument(path)
    try:
        doc.init_forms()
    except Exception:  # noqa: BLE001 - documents without forms
        pass
    for dpi in DPIS:
        d = os.path.join(out, "pdfium", str(dpi))
        os.makedirs(d, exist_ok=True)
        for i in range(len(doc)):
            page = doc[i]
            bitmap = page.render(scale=dpi / 72, may_draw_forms=True, rev_byteorder=True,
                                 fill_color=(255, 255, 255, 255))
            w, h, stride = bitmap.width, bitmap.height, bitmap.stride
            buf = bytes(bitmap.buffer)
            channels = stride // w if w else 3
            rows = []
            for y in range(h):
                row = buf[y * stride:y * stride + w * channels]
                if channels == 4:
                    row = b"".join(row[x:x + 3] for x in range(0, len(row), 4))
                rows.append(row[: w * 3])
            with open(os.path.join(d, f"page-{i + 1}.ppm"), "wb") as f:
                f.write(f"P6\n{w} {h}\n255\n".encode() + b"".join(rows))
    return len(doc)


def pdfium_isolated(path, out):
    """PDFium in a child process: a document that exhausts the container's memory (a huge page at
    300 dpi) is then killed alone, and recorded as failed, instead of ending the whole run."""
    child = subprocess.run(
        [sys.executable, os.path.abspath(__file__), "--pdfium", path, out],
        timeout=TIMEOUT * len(DPIS), stdout=subprocess.PIPE, stderr=subprocess.PIPE,
    )
    if child.returncode != 0:
        reason = child.stderr.decode(errors="replace").strip().splitlines()[-1:] or [""]
        raise RuntimeError(f"exit {child.returncode} (a kill is -9: out of memory?) {reason[0][:150]}")
    return int(child.stdout.decode().strip())


def main():
    if sys.argv[1:2] == ["--pdfium"]:
        print(pdfium_render(sys.argv[2], sys.argv[3]))
        return
    names = sorted(n for n in os.listdir("/in") if n.lower().endswith(".pdf"))
    for name in names:
        path = os.path.join("/in", name)
        out = os.path.join("/out", name)
        os.makedirs(out, exist_ok=True)
        status = []
        for label, fn in (("mupdf", mupdf), ("pdfium", pdfium_isolated)):
            try:
                status.append(f"{label} ok {fn(path, out)} pages")
            except Exception as e:  # noqa: BLE001 - recorded per file
                status.append(f"{label} failed: {type(e).__name__}: {str(e)[:200]}")
        with open(os.path.join(out, "status"), "w") as f:
            f.write("\n".join(status) + "\n")
        print(name, "|", "; ".join(status), flush=True)


if __name__ == "__main__":
    try:
        main()
    except Exception:
        traceback.print_exc()
        sys.exit(1)
