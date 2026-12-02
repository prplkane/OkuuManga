"""Exercise Discover in a disposable Windows profile with OPDS, a direct CBZ and optional live MangaDex."""

import argparse
from contextlib import closing, contextmanager
from hashlib import sha256
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
import os
from pathlib import Path
import re
import sqlite3
from threading import Thread
import time
from xml.etree import ElementTree
from zipfile import ZipFile

from playwright.sync_api import expect, sync_playwright

from test_library_beta import source
from test_windows_installer import disposable_profile, launch


@contextmanager
def provider(root):
    archives = {}
    for i, title in enumerate(("Harbor", "Orbit")):
        path = root / (title + ".cbz")
        source(path, title, 80+i*20, artwork=True)
        archives["/"+path.name] = path.read_bytes()
    ranges = []
    feed = '<feed xmlns="http://www.w3.org/2005/Atom"><entry><id>{}</id><title>{}</title><link {}/></entry></feed>'

    class Handler(BaseHTTPRequestHandler):
        def log_message(self, *args):
            pass

        def do_GET(self):
            if self.path in ("/catalog", "/shelf"):
                entry = ("shelf", "Comics", 'type="application/atom+xml" href="/shelf"') if self.path == "/catalog" else (
                    "harbor-chapter", "Harbor", 'rel="http://opds-spec.org/acquisition" type="application/vnd.comicbook+zip" href="/Harbor.cbz"')
                data = feed.format(*entry).encode()
                self.send_response(200)
                self.send_header("Content-Type", "application/atom+xml")
                self.send_header("Content-Length", str(len(data)))
                self.end_headers()
                self.wfile.write(data)
                return
            if self.path not in archives:
                self.send_error(404)
                return
            data = archives[self.path]
            offset = 0
            partial = self.headers.get("Range")
            if partial:
                offset = int(re.fullmatch(r"bytes=(\d+)-", partial)[1])
            self.send_response(206 if partial else 200)
            self.send_header("ETag", '"edition-one"')
            self.send_header("Accept-Ranges", "bytes")
            self.send_header("Content-Type", "application/vnd.comicbook+zip")
            self.send_header("Content-Length", str(len(data)-offset))
            if partial:
                self.send_header("Content-Range", f"bytes {offset}-{len(data)-1}/{len(data)}")
            self.end_headers()
            if self.path == "/Orbit.cbz":
                first = not ranges
                ranges.append((offset, self.headers.get("If-Range")))
                if first:
                    self.wfile.write(data[:len(data)//2])
                    self.close_connection = True
                    return
            self.wfile.write(data[offset:])

    server = ThreadingHTTPServer(("127.0.0.1", 0), Handler)
    worker = Thread(target=server.serve_forever, daemon=True)
    worker.start()
    try:
        yield f"http://127.0.0.1:{server.server_port}", archives, ranges
    finally:
        server.shutdown()
        worker.join()
        server.server_close()


def discover(page):
    page.get_by_role("tab", name="Discover").press("Enter")
    return page.get_by_role("region", name="Download queue")


def wait_for_mangadex(job, db):
    open_book = job.get_by_role("button", name="Open in Library")
    retry = job.get_by_role("button", name=re.compile("^(Retry|Resume) download$"))
    deadline = time.monotonic() + 600
    idle_deadline = time.monotonic() + 220
    last = None
    retried_at = None
    query = """SELECT j.state, j.reason, j.retry_at, j.manifest IS NOT NULL,
                      count(p.number), coalesce(sum(p.done),0), coalesce(sum(p.saved),0)
               FROM download_jobs AS j LEFT JOIN download_parts AS p ON p.job=j.id
               WHERE j.title LIKE 'Ubunchu!%' GROUP BY j.id"""
    with closing(sqlite3.connect(db.resolve().as_uri() + "?mode=ro", uri=True)) as conn:
        while time.monotonic() < min(deadline, idle_deadline):
            if open_book.is_visible():
                return open_book
            snapshot = conn.execute(query).fetchone()
            if snapshot is None:
                raise AssertionError("The visible Ubunchu! job was missing from the queue database.")
            state, reason, due_ms, manifest, count, done, saved = snapshot
            if snapshot != last:
                print(f"MangaDex {state}: manifest={bool(manifest)}, pages={done}/{count}, "
                      f"bytes={saved}" + (f", {reason}" if reason else ""), flush=True)
                idle_deadline = time.monotonic() + 220
                last = snapshot
            if due_ms:
                retry_time = time.monotonic() + due_ms / 1000 - time.time()
                if retry_time > deadline:
                    raise AssertionError(f"Provider cooldown exceeds the live check window: {reason}")
                idle_deadline = max(idle_deadline, retry_time + 15)
            if state in ("failed", "interrupted", "paused") and retry.is_visible():
                if retried_at is None:
                    retry.press("Enter")
                    retried_at = time.monotonic()
                elif time.monotonic() - retried_at > 5:
                    raise AssertionError(f"Live download stopped after retry: {snapshot}")
            time.sleep(2)
    raise AssertionError(f"Live download did not finish within its progress window: {last}")


def live_mangadex(page, queue, db):
    page.get_by_role("searchbox", name="MangaDex title or series link").fill("Ubunchu!")
    page.get_by_role("button", name="Search series").press("Enter")
    page.get_by_role("button", name="Open Ubunchu!", exact=True).wait_for(timeout=45000)
    page.get_by_role("button", name="Open Ubunchu!", exact=True).press("Enter")
    chapters = page.get_by_role("region", name="Series chapters")
    expect(chapters.get_by_role("combobox", name="Chapter language")).to_have_value("en", timeout=45000)
    chapters.get_by_role("button", name="Save series", exact=True).press("Enter")
    expect(chapters.get_by_role("button", name="Unsave series")).to_be_enabled()
    chapter = chapters.get_by_role("checkbox", name=re.compile(r"^Select (Vol\. [^·]+ · )?Chapter 1$"))
    chapter.check()
    download = chapters.get_by_role("button", name="Download missing (1)")
    expect(download).to_be_enabled()
    download.press("Enter")
    job = queue.get_by_role("listitem").filter(has_text="Ubunchu!")
    expect(job).to_have_count(1, timeout=30000)
    open_book = wait_for_mangadex(job, db)
    expect(job).to_have_count(1)
    open_book.press("Enter")
    row = page.locator(".queue-table tbody tr").filter(has_text="Ubunchu!")
    expect(row).to_contain_text("Chapter 1")
    row.get_by_role("button", name="Convert", exact=True).press("Enter")
    expect(row).to_contain_text("Converted", timeout=90000)
    with closing(sqlite3.connect(db)) as conn:
        output, = conn.execute("SELECT output_path FROM conversion_cache ORDER BY rowid DESC LIMIT 1").fetchone()
    with ZipFile(output) as book:
        package = ElementTree.fromstring(book.read("META-INF/container.xml")).find(".//{*}rootfile").attrib["full-path"]
        opf = ElementTree.fromstring(book.read(package))
        assert "Chapter 1" in opf.findtext(".//{*}title")
        assert "Hiroshi Seo" in [x.text for x in opf.findall(".//{*}creator")]
        assert len(opf.findall(".//{*}spine/{*}itemref")) == 12
    print("Live MangaDex search, English edition selection, saved series, download and Library handoff passed. "
          "Converted Ubunchu! chapter 1 contained 12 pages and credited Hiroshi Seo.", flush=True)


def verify(exe, live=False):
    with disposable_profile() as root, provider(root) as (url, archives, ranges), sync_playwright() as pw:
        profile = root/"profile"
        local, roaming = profile/"AppData/Local", profile/"AppData/Roaming"
        for folder in (local, roaming):
            folder.mkdir(parents=True)
        env = dict(os.environ, USERPROFILE=str(profile), LOCALAPPDATA=str(local), APPDATA=str(roaming),
                   WEBVIEW2_USER_DATA_FOLDER=str(root/"web"), OKUU_KOBO_MOUNTS=str(root/"empty"))
        with launch(pw, exe, env) as (page, _):
            queue = discover(page)
            add = page.get_by_role("region", name="Add a chapter")
            add.get_by_role("combobox", name="Source").select_option("opds")
            add.get_by_role("textbox", name="Catalog URL").fill(url+"/catalog")
            add.get_by_role("button", name="Browse catalog").press("Enter")
            add.get_by_role("button", name="Open catalog Comics").press("Enter")
            download = add.get_by_role("button", name="Download Harbor")
            download.press("Enter")
            harbor = queue.get_by_role("listitem").filter(has_text="Harbor")
            expect(harbor.get_by_role("button", name="Open in Library")).to_be_visible(timeout=45000)
            download.press("Enter")
            expect(add.get_by_text("Harbor is already in your library.")).to_be_visible()
            expect(harbor).to_have_count(1)
            add.get_by_role("combobox", name="Source").select_option("archive")
            add.get_by_role("textbox", name="CBZ archive URL").fill(url+"/Orbit.cbz")
            add.get_by_role("textbox", name=re.compile("Chapter title")).fill("Orbit")
            add.get_by_role("button", name="Download chapter").press("Enter")
            orbit = queue.get_by_role("listitem").filter(has_text="Orbit")
            expect(orbit.get_by_text("Interrupted", exact=True)).to_be_visible(timeout=45000)
            expect(orbit.locator(".download-reason")).not_to_be_empty()
            expect(orbit.get_by_role("progressbar")).to_be_visible()
        with launch(pw, exe, env) as (page, _):
            queue = discover(page)
            orbit = queue.get_by_role("listitem").filter(has_text="Orbit")
            expect(orbit.get_by_role("button", name="Open in Library")).to_be_visible(timeout=45000)
            assert ranges == [(0, None), (len(archives["/Orbit.cbz"])//2, '"edition-one"')], ranges
            db, = roaming.glob("*/library.sqlite")
            with closing(sqlite3.connect(db)) as conn:
                imported = [Path(row[0]) for row in conn.execute("SELECT source_path FROM source_items")]
                assert len(imported) == 2
                assert {sha256(p.read_bytes()).digest() for p in imported} == {sha256(b).digest() for b in archives.values()}
            print("Nested OPDS catalog, single import after a duplicate request and direct CBZ resume passed. "
                  "Restart requested the exact saved byte offset and both imported files matched the originals.", flush=True)
            if live:
                live_mangadex(page, queue, db)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("exe", type=Path)
    parser.add_argument("--live-mangadex", action="store_true")
    args = parser.parse_args()
    verify(args.exe.resolve(strict=True), args.live_mangadex)
