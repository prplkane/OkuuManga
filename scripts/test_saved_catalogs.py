"""Save named OPDS connections, restart the Windows app and verify chapter acquisition."""

import argparse
from contextlib import closing, contextmanager
from dataclasses import dataclass
from hashlib import sha256
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
import os
from pathlib import Path
import re
import sqlite3
from threading import Thread
from uuid import uuid4
from xml.sax.saxutils import escape

from playwright.sync_api import expect, sync_playwright
import pywintypes
import win32cred

from test_windows_installer import disposable_profile, launch
from test_library_beta import source


@dataclass
class CatalogCase:
    provider: str
    name: str
    address: str
    key: str
    steps: list[str]
    title: str
    original: bytes


@contextmanager
def local_catalog(root, provider, name, title):
    key = uuid4().hex
    source_path = root / (title + ".cbz")
    source(source_path, title, 80 if provider == "komga" else 100, artwork=True)
    archive = source_path.read_bytes()
    base = "/shelves"
    catalog = base + ("/opds/v1.2/catalog" if provider == "komga" else "/api/opds/" + key)
    shelf = catalog + "/recent"
    book = (base + "/api/v1/books/1/file" if provider == "komga" else shelf + "/download/ch1.cbz")

    class Handler(BaseHTTPRequestHandler):
        def log_message(self, *args):
            pass

        def do_GET(self):
            if provider == "komga" and self.headers.get("X-API-Key") != key:
                self.send_error(401)
                return
            if self.path == catalog:
                entry = f'<id>recent</id><title>Recent books</title><link type="application/atom+xml" href="{shelf}"/>'
            elif self.path == shelf:
                entry = (f'<id>{escape(self.path)}</id><title>{escape(title)}</title><author><name>A. Reed</name></author>'
                         f'<link type="application/x-cbz" rel="http://opds-spec.org/acquisition" href="{book}"/>')
            elif self.path == book:
                self.send_response(200)
                self.send_header("Content-Type", "application/zip")
                self.send_header("Content-Length", str(len(archive)))
                self.end_headers()
                self.wfile.write(archive)
                return
            else:
                self.send_error(404)
                return
            data = ('<feed xmlns="http://www.w3.org/2005/Atom"><entry>' + entry + '</entry></feed>').encode()
            self.send_response(200)
            self.send_header("Content-Type", "application/atom+xml")
            self.send_header("Content-Length", str(len(data)))
            self.end_headers()
            self.wfile.write(data)

    with ThreadingHTTPServer(("127.0.0.1", 0), Handler) as server:
        thread = Thread(target=server.serve_forever, daemon=True)
        thread.start()
        try:
            address = f"http://127.0.0.1:{server.server_port}" + (base if provider == "komga" else catalog)
            yield CatalogCase(provider, name, address, key, ["Recent books"], title, archive)
        finally:
            server.shutdown()
            thread.join()


def verify(exe, cases, screenshots=None):
    with disposable_profile("okuu-saved-catalogs-") as root, sync_playwright() as pw:
        profile = root / "profile"
        local, roaming = profile / "AppData/Local", profile / "AppData/Roaming"
        for directory in (local, roaming):
            directory.mkdir(parents=True)
        env = dict(os.environ, USERPROFILE=str(profile), LOCALAPPDATA=str(local), APPDATA=str(roaming),
                   WEBVIEW2_USER_DATA_FOLDER=str(root / "web"), OKUU_KOBO_MOUNTS=str(root / "empty"))
        errors = []

        def open_discover(page, theme, width):
            assert page.title() == "OkuuManga" and page.url.startswith("http://tauri.localhost/")
            page.on("pageerror", lambda error: errors.append(str(error)))
            page.on("console", lambda msg: errors.append(msg.text) if msg.type == "error" else None)
            page.set_viewport_size({"width": width, "height": 850})
            page.get_by_role("tab", name="Settings").press("Enter")
            page.get_by_role("button", name=theme, exact=True).press("Enter")
            page.get_by_role("tab", name="Discover").press("Enter")
            return page.get_by_role("region", name="Saved catalogs")

        def download(section, case):
            section.get_by_role("button", name="Open " + case.name, exact=True).press("Enter")
            catalog = section.get_by_role("region", name="Browsing " + case.name)
            for step in case.steps:
                catalog.get_by_role("button", name="Open catalog " + step, exact=True).press("Enter")
            expect(catalog.get_by_role("button", name="Back")).to_be_enabled()
            catalog.get_by_role("button", name=re.compile(r"^Download .*" + re.escape(case.title))).press("Enter")

        def remove(section, case):
            section.get_by_role("button", name="Edit " + case.name).press("Enter")
            section.get_by_role("button", name="Remove catalog").press("Enter")
            section.get_by_role("button", name="Remove connection").press("Enter")
            expect(section.get_by_text(case.name + " removed.", exact=True)).to_be_visible()
            expect(section.get_by_role("button", name="Open " + case.name)).to_have_count(0)

        try:
            with launch(pw, exe, env) as (page, _):
                section = open_discover(page, "Light", 1280)
                for case in cases:
                    section.get_by_role("button", name="Add catalog").press("Enter")
                    field = section.get_by_role("textbox", name="Catalog name")
                    expect(field).to_be_focused()
                    field.fill(case.name + " draft")
                    section.get_by_label("Catalog service").select_option(case.provider)
                    section.get_by_label("Server or OPDS URL", exact=False).fill(case.address)
                    if case.provider == "komga":
                        section.get_by_label("Komga API key", exact=False).fill(case.key)
                    section.get_by_role("button", name="Save catalog").press("Enter")
                    section.get_by_role("button", name="Edit " + case.name + " draft").press("Enter")
                    section.get_by_role("textbox", name="Catalog name").fill(case.name)
                    section.get_by_role("button", name="Save catalog").press("Enter")
                    expect(section.get_by_role("button", name="Open " + case.name)).to_be_visible()
                first = cases[0]
                for key in (uuid4().hex, first.key):
                    section.get_by_role("button", name="Edit " + first.name).press("Enter")
                    section.get_by_label("Komga API key", exact=False).fill(key)
                    section.get_by_role("button", name="Save catalog").press("Enter")
                    expect(section.get_by_text(first.name + " saved.", exact=True)).to_be_visible()
                    if key != first.key:
                        section.get_by_role("button", name="Open " + first.name, exact=True).press("Enter")
                        expect(section.get_by_role("alert")).to_contain_text("denied access")
                if screenshots:
                    screenshots.mkdir(parents=True, exist_ok=True)
                    section.screenshot(path=screenshots / "saved-catalogs-light.png")
                assert not page.locator("vite-error-overlay").count()
            with launch(pw, exe, env) as (page, _):
                section = open_discover(page, "Dark", 700)
                for case in cases:
                    expect(section.get_by_role("button", name="Open " + case.name)).to_be_visible()
                    download(section, case)
                    job = page.get_by_role("region", name="Download queue").get_by_role("listitem").filter(has_text=case.title)
                    expect(job).to_have_count(1)
                    expect(job.get_by_role("button", name="Open in Library")).to_be_visible(timeout=60000)
                    section.get_by_role("button", name="Open in Library").press("Enter")
                    expect(page.get_by_role("tab", name="Library")).to_have_attribute("aria-selected", "true")
                    expect(page.locator(".queue-table .queue-row-selected")).to_contain_text(case.title)
                    page.get_by_role("tab", name="Discover").press("Enter")
                if screenshots:
                    section.screenshot(path=screenshots / "open-catalog-dark.png")
                assert page.evaluate("document.documentElement.scrollWidth <= innerWidth")
                assert not page.locator("vite-error-overlay").count()
            db, = roaming.glob("*/library.sqlite")
            with closing(sqlite3.connect(db)) as conn:
                job_ids = conn.execute("SELECT id FROM download_jobs WHERE state='complete'").fetchall()
                assert len(job_ids) == len(cases)
                sources = [Path(p) for p, in conn.execute("SELECT source_path FROM source_items")]
                assert len(sources) == len(cases)
                assert {sha256(p.read_bytes()).digest() for p in sources} == {sha256(c.original).digest() for c in cases}
                stored = "\n".join(conn.iterdump())
                vault_ids = [key for key, in conn.execute("SELECT credential FROM saved_catalogs")]
                for case in cases:
                    assert case.key not in stored and case.key.encode() not in db.read_bytes()
            with launch(pw, exe, env) as (page, _):
                section = open_discover(page, "Light", 1280)
                download(section, cases[0])
                expect(section.get_by_text(re.compile("is in Library"))).to_be_visible()
                for case in cases:
                    remove(section, case)
            with closing(sqlite3.connect(db)) as conn:
                assert conn.execute("SELECT id FROM download_jobs WHERE state='complete'").fetchall() == job_ids
                assert conn.execute("SELECT count(*) FROM source_items").fetchone() == (len(cases),)
                assert not conn.execute("SELECT id FROM saved_catalogs UNION SELECT id FROM retired_catalog_keys").fetchall()
            for key in vault_ids:
                try:
                    win32cred.CredRead(key + ".OkuuManga.Discover", win32cred.CRED_TYPE_GENERIC)
                except pywintypes.error as exc:
                    if exc.winerror != 1168:
                        raise
                else:
                    raise AssertionError("Removing the test catalog left its key in Windows Credential Manager.")
            assert not errors, errors
            print("Both named catalogs survived restart. Each chapter opened in Library and matched its server archive. "
                  "A repeat download reused the job. Removing the connections kept both books. Light and dark keyboard checks passed.", flush=True)
        finally:
            # A failed UI assertion must also retire secrets belonging to this disposable test profile.
            for db in roaming.glob("*/library.sqlite"):
                with closing(sqlite3.connect(db)) as conn:
                    if not conn.execute("SELECT 1 FROM sqlite_master WHERE name='saved_catalogs'").fetchone():
                        continue
                    keys = conn.execute("SELECT credential FROM saved_catalogs WHERE credential IS NOT NULL UNION SELECT id FROM retired_catalog_keys").fetchall()
                for key, in keys:
                    try:
                        win32cred.CredDelete(key + ".OkuuManga.Discover", win32cred.CRED_TYPE_GENERIC)
                    except pywintypes.error as exc:
                        if exc.winerror != 1168:
                            raise


def verify_fixture(exe, screenshots=None):
    with (disposable_profile() as root,
          local_catalog(root, "komga", "Studio shelves", "Paper Kites") as komga,
          local_catalog(root, "kavita", "Evening manga", "Moon Garden") as kavita):
        verify(exe, [komga, kavita], screenshots)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("exe", type=Path)
    parser.add_argument("--screenshots", type=Path)
    args = parser.parse_args()
    verify_fixture(args.exe.resolve(strict=True), args.screenshots)
