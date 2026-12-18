"""Measure Windows release CLI memory and repeat Kobo reads on a disposable library."""

import argparse
import hashlib
from io import BytesIO
import json
import os
from pathlib import Path
import subprocess
import tempfile
import time
from zipfile import ZipFile

from PIL import Image
import psutil


def measure(binary, root, *args):
    # Drain stdout only after exit. A file keeps a verbose CLI from filling a pipe.
    with tempfile.TemporaryFile() as output:
        process = psutil.Popen([binary, *args], cwd=root, stdout=output, stderr=subprocess.STDOUT)
        peak = reads = 0
        while process.poll() is None:
            try:
                peak = max(peak, process.memory_info().peak_wset)
                reads = max(reads, process.io_counters().read_bytes)
            except psutil.NoSuchProcess:
                break
            time.sleep(0.002)
        process.wait()
        output.seek(0)
        result = output.read().decode("utf-8", errors="replace")
        if process.returncode:
            raise RuntimeError(result)
        print(f"{' '.join(args[:2])} used {peak/2**20:.1f} MiB peak and read {reads/2**20:.1f} MiB")
        return result, peak, reads


def verify(binary, root):
    result, peak, _ = measure(binary, root, "bench", "200")
    print(result.strip())
    assert 0 < peak < 300_000_000, peak

    books = root / "books"
    books.mkdir()
    pages = []
    for _ in range(4):
        data = BytesIO()
        Image.effect_noise((1400, 2000), 45).save(data, format="JPEG", quality=85)
        pages.append(data.getvalue())
    with ZipFile(books / "Sky_v01_c001.cbz", "w") as cbz:
        for n in range(200):
            cbz.writestr(f"{n+1:03}.jpg", pages[n % len(pages)])
    output = root / "Sky.kepub.epub"
    result, peak, _ = measure(binary, root, "convert", "books/Sky_v01_c001.cbz", "-o", output.name, "--json")
    report = json.loads(result)
    print(f"Detailed pages took {report['elapsed_ms']} ms")
    assert 0 < peak < 300_000_000, peak
    with output.open("rb") as file:
        assert hashlib.file_digest(file, "sha256").hexdigest() == report["output_sha256"]
    with ZipFile(output) as book:
        assert book.testzip() is None
        assert len([name for name in book.namelist() if name.startswith("OEBPS/images/")]) == 200

    mount = root / "reader"
    (mount / ".kobo").mkdir(parents=True)
    (mount / ".kobo/version").write_text("N365-SYNTHETIC-A,kernel,4.40.1,x,x,00000000-0000-0000-0000-000000000391")
    measure(binary, root, "scan-folder", "books", "--db", "library.sqlite")

    def kobo(action, *args):
        result, _, reads = measure(binary, root, "kobo", action, "--mount", "reader",
                                   "--db", "library.sqlite", "--cache-dir", "cache", *args)
        return json.loads(result), reads

    catalog, _ = kobo("status")
    volume = catalog["library"][0]["id"]
    plan, _ = kobo("preview", "--volume", volume)
    kobo("apply", "--volume", volume, "--preview-id", plan["token"])
    sent = mount / plan["incoming"][0]["path"]
    old = time.time() - 60
    os.utime(sent, (old, old))
    first, cold = kobo("status")
    second, warm = kobo("status")
    assert first["books"] == second["books"] and len(first["books"]) == 1
    assert cold >= sent.stat().st_size and 0 < warm < sent.stat().st_size // 10, (cold, warm)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("binary", type=Path)
    args = parser.parse_args()
    if os.name != "nt":
        parser.error("This check uses Windows peak working set and I/O counters.")
    with tempfile.TemporaryDirectory(prefix="okuu-performance-") as scratch:
        verify(args.binary.resolve(strict=True), Path(scratch))
