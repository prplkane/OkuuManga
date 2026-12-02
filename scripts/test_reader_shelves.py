"""Check saved reader shelves and anchored book editing in the packaged Windows app."""

import argparse
from contextlib import closing
from hashlib import sha256
import os
from pathlib import Path
import re
import sqlite3
from urllib.parse import quote
from zipfile import ZipFile

from playwright.sync_api import expect, sync_playwright

from test_reader_views import fixture, picture
from test_windows_installer import disposable_profile, launch


def seed(reader):
    fixture(reader)
    catalog = reader / ".kobo/KoboReader.sqlite"
    with closing(sqlite3.connect(catalog)) as db, db:
        db.executescript("""
            ALTER TABLE content ADD COLUMN Attribution TEXT DEFAULT 'A. Reed';
            CREATE TABLE Shelf(Id TEXT PRIMARY KEY, InternalName TEXT, Name TEXT, Type TEXT,
                CreationDate TEXT, LastModified TEXT, _IsDeleted BOOL, _IsVisible BOOL, _IsSynced BOOL);
            CREATE TABLE ShelfContent(ShelfName TEXT, ContentId TEXT, DateModified TEXT,
                _IsDeleted BOOL, _IsSynced BOOL, PRIMARY KEY(ShelfName, ContentId));
            INSERT INTO Shelf VALUES('weekend', 'Weekend reads', 'Weekend reads', 'UserTag',
                '2026-01-01', '2026-01-01', 0, 1, 0);
            INSERT INTO Shelf VALUES('empty', 'Empty shelf', 'Empty shelf', 'UserTag',
                '2026-01-01', '2026-01-01', 0, 1, 0);
            INSERT INTO ShelfContent SELECT 'Weekend reads', ContentID, '2026-01-01', 0, 0
                FROM content WHERE Title LIKE '001 - %';
        """)
        for series in ("Paper Satellites", "Red Harbor"):
            for number in (1, 2):
                db.execute("""UPDATE content SET Series=?, SeriesID=?, SeriesNumber=?, SeriesNumberFloat=?
                    WHERE Title=?""", (series, series, str(number), number, f"{number:03} - {series} Vol.{number}"))
        for number in range(3, 18):
            title = f"Paper Satellites · Ch. {number}"
            path = reader / "Books" / (title + ".cbz")
            with ZipFile(path, "w") as archive:
                archive.writestr("01.png", picture("Paper Satellites", number))
            key = "file:///mnt/onboard/" + quote(path.relative_to(reader).as_posix())
            db.execute("""INSERT INTO content(ContentID, ContentType, Title, Series, SeriesID, SeriesNumber,
                SeriesNumberFloat, ReadStatus, ___PercentRead, IsDownloaded)
                VALUES(?, 6, ?, 'Paper Satellites', 'Paper Satellites', ?, ?, 1, 37.5, 1)""",
                       (key, title, str(number), number))
            db.execute("INSERT INTO Bookmark VALUES(?, 'page-2')", (key,))
    return catalog


def reader_state(catalog):
    with closing(sqlite3.connect(catalog)) as db:
        assert db.execute("PRAGMA integrity_check").fetchall() == [("ok",)]
        titles = dict(db.execute("SELECT ContentID,Title FROM content"))
        stable = [db.execute(f"SELECT {columns} FROM {table} ORDER BY 1,2").fetchall()
                  for columns, table in (("ContentID,Series,SeriesNumber,ReadStatus,___PercentRead,Attribution", "content"),
                                         ("*", "Bookmark"), ("*", "Shelf"), ("*", "ShelfContent"))]
        return titles, stable


def button(region, name):
    return region.get_by_role("button", name=name, exact=True)


def positions(page):
    return page.evaluate("""() => {
      const list = document.querySelector('[aria-label="Reader books"]');
      const values = [scrollX, scrollY];
      for (let el = list; el; el = el.parentElement) values.push(el.scrollTop, el.scrollLeft);
      for (const card of list.children) {
        const r = card.getBoundingClientRect();
        values.push(r.x, r.y, r.width, r.height);
      }
      return values;
    }""")


def check_position(page, before):
    after = positions(page)
    assert len(after) == len(before)
    assert max(abs(a-b) for a, b in zip(after, before)) <= 1, "Editing moved the book grid"


def check_editor(page, region, catalog, title, new_title, number, shots, theme):
    trigger = button(region, "Edit " + title)
    trigger.scroll_into_view_if_needed()
    trigger.focus()
    assert trigger.evaluate("""el => {
      for (; el; el = el.parentElement) if (el.scrollTop > 120) return true;
      return false;
    }"""), "The selected chapter must be below the first screen"
    initial = positions(page)
    titles, stable = reader_state(catalog)
    key, = (key for key, old in titles.items() if old == title)
    for approve in (False, True):
        trigger.press("Enter")
        dialog = page.get_by_role("dialog", name="Edit book")
        field = dialog.get_by_role("textbox", name="Book title")
        expect(field).to_be_focused()
        expect(field).to_have_value(title)
        series = dialog.get_by_role("textbox", name="Series name")
        index = dialog.get_by_role("textbox", name="Series number")
        expect(series).to_have_value("Paper Satellites")
        expect(index).to_have_value(str(number))
        for control in (series, index, button(dialog, "Preview changes"), button(dialog, "Cancel edit")):
            page.keyboard.press("Tab")
            expect(control).to_be_focused()
        page.keyboard.press("Shift+Tab")
        expect(button(dialog, "Preview changes")).to_be_focused()
        field.focus()
        assert dialog.evaluate("""d => {
          const r = d.getBoundingClientRect();
          return d.matches(':modal') && r.left >= 0 && r.top >= 0
            && r.right <= innerWidth && r.bottom <= innerHeight;
        }""")
        check_position(page, initial)
        if shots and not approve:
            page.screenshot(path=shots / f"{theme.lower()}-card-editor.png")
        field.fill(new_title)
        button(dialog, "Preview changes").press("Enter")
        review = page.get_by_role("dialog", name="Preview changes")
        expect(review.get_by_role("heading", name="Preview changes")).to_be_focused()
        expect(review.locator("dd")).to_have_text(["From " + title, "To " + new_title])
        check_position(page, initial)
        assert reader_state(catalog) == (titles, stable)
        if approve:
            button(review, "Apply on Kobo").press("Enter")
            expect(button(region, "Edit " + new_title)).to_be_focused(timeout=15000)
            expect(page.get_by_role("dialog")).to_have_count(0)
        else:
            button(review, "Back to editing").press("Enter")
            expect(field).to_be_focused()
            expect(field).to_have_value(new_title)
            field.press("Escape")
            expect(trigger).to_be_focused()
            check_position(page, initial)
            assert reader_state(catalog) == (titles, stable)
    titles[key] = new_title
    assert reader_state(catalog) == (titles, stable)


def verify(exe, shots=None):
    with disposable_profile() as root:
        reader = root / "reader"
        catalog = seed(reader)
        def hashes():
            return {p.name: sha256(p.read_bytes()).digest() for p in (reader / "Books").glob("*.cbz")}
        original = hashes()
        profile = root / "profile"
        local, roaming = profile / "AppData/Local", profile / "AppData/Roaming"
        for folder in (local, roaming):
            folder.mkdir(parents=True)
        env = dict(os.environ, USERPROFILE=str(profile), APPDATA=str(roaming), LOCALAPPDATA=str(local),
                   WEBVIEW2_USER_DATA_FOLDER=str(root / "webview"), OKUU_KOBO_MOUNTS=str(reader))
        if shots:
            shots.mkdir(parents=True, exist_ok=True)
        errors = []
        with sync_playwright() as pw:
            for theme, mode, width, number in (("Light", "Grid", 1100, 16), ("Dark", "List", 680, 14)):
                with launch(pw, exe, env) as (page, _):
                    page.on("pageerror", lambda e: errors.append(str(e)))
                    page.on("console", lambda m: errors.append(m.text) if m.type == "error" else None)
                    page.set_viewport_size({"width": width, "height": 770})
                    page.get_by_role("tab", name="Settings").press("Enter")
                    button(page, theme).press("Enter")
                    page.get_by_role("tab", name="My Reader").press("Enter")
                    region = page.get_by_role("region", name="Books on this reader")
                    expect(button(region, "Series")).to_have_attribute("aria-pressed", "true")
                    expect(button(region, "Suggestions")).to_have_attribute("aria-expanded", "false")
                    expect(page.get_by_text("Import a volume into the library to send it to this Kobo.")).to_be_visible()
                    expect(page.get_by_role("alert")).to_have_count(0)
                    button(region, mode).press("Enter")
                    shelves = region.get_by_role("list", name="Saved series")
                    expect(shelves.get_by_role("listitem")).to_have_count(3)
                    page.wait_for_function("""() => {
                      const covers = [...document.querySelectorAll('.stack-front img')];
                      return covers.length === 3 && covers.every(i => i.src.startsWith('data:image/jpeg;') && i.complete && i.naturalWidth);
                    }""")
                    if shots:
                        shelves.scroll_into_view_if_needed()
                        region.screenshot(path=shots / f"{theme.lower()}-series.png")
                    button(shelves, "Open No series, 2 books").press("Enter")
                    books = region.get_by_role("list", name="Reader books")
                    expect(books.get_by_role("listitem")).to_have_count(2)
                    expect(books.locator("strong")).to_have_text(["Ch.1", "Ch.2"])
                    button(region, "Back to Series").press("Enter")
                    expect(button(shelves, "Open No series, 2 books")).to_be_focused()
                    button(region, "Collections").press("Enter")
                    collections = region.get_by_role("list", name="Saved collections")
                    expect(button(collections, "Open Empty shelf, 0 books")).to_be_visible()
                    button(collections, "Open Weekend reads, 2 books").press("Enter")
                    expect(books.locator("strong")).to_have_text(["001 - Paper Satellites Vol.1", "001 - Red Harbor Vol.1"])
                    button(region, "Back to Collections").press("Enter")
                    expect(button(collections, "Open Weekend reads, 2 books")).to_be_focused()
                    button(region, "All books").press("Enter")
                    expect(region.get_by_role("combobox", name="Series", exact=True)).to_be_visible()
                    region.get_by_role("textbox", name="Search books").fill("Red Harbor")
                    expect(books.get_by_role("listitem")).to_have_count(2)
                    button(region, "Series").press("Enter")
                    button(shelves, "Open Paper Satellites, 17 books").press("Enter")
                    expect(books.get_by_role("listitem")).to_have_count(17)
                    title = f"Paper Satellites · Ch. {number}"
                    expect(books.locator("strong").nth(number - 1)).to_have_text(title)
                    check_editor(page, region, catalog, title, title + " (revised)", number, shots, theme)
                    assert page.evaluate("document.documentElement.scrollWidth <= innerWidth")
                    button(region, "Collections").press("Enter")
                with launch(pw, exe, env) as (page, _):
                    page.get_by_role("tab", name="My Reader").press("Enter")
                    region = page.get_by_role("region", name="Books on this reader")
                    expect(button(region, "Collections")).to_have_attribute("aria-pressed", "true")
                    expect(button(region, mode)).to_have_attribute("aria-pressed", "true")
                    button(region, "Series").press("Enter")
                    button(region, "Open Paper Satellites, 17 books").press("Enter")
                    expect(button(region, "Edit " + title + " (revised)")).to_have_count(1)
        assert not errors, errors
        assert hashes() == original
        print("Passed saved shelves, real covers, unfiled books, deep card editing, keyboard review, "
              "unchanged scroll and grid, cancellation, approval and restart in Light Grid and Dark List.", flush=True)


def verify_names_and_groups(exe):
    with disposable_profile() as root, sync_playwright() as pw:
        first, second = root / "travel", root / "desk"
        dbpath, other = seed(first), seed(second)
        version = second / ".kobo/version"
        version.write_text(version.read_text().replace("N365-SYNTHETIC", "N365-SECOND"))
        def files():
            return {p.name: sha256(p.read_bytes()).digest() for p in (first/"Books").glob("*.cbz")}
        original_files = files()
        initial, untouched = reader_state(dbpath), reader_state(other)
        profile = root / "profile"
        local, roaming = profile / "AppData/Local", profile / "AppData/Roaming"
        for folder in (local, roaming):
            folder.mkdir(parents=True)
        env = dict(os.environ, USERPROFILE=str(profile), APPDATA=str(roaming), LOCALAPPDATA=str(local),
                   WEBVIEW2_USER_DATA_FOLDER=str(root / "web"), OKUU_KOBO_MOUNTS=str(first))

        def open_reader(page):
            page.get_by_role("tab", name="My Reader").press("Enter")
            return page.get_by_role("combobox", name="Connected reader")

        def rename(page, name):
            trigger = button(page, "Rename reader")
            expect(page.get_by_role("button", name="Preview sync")).to_be_visible()
            expect(trigger).to_be_enabled()
            trigger.press("Enter")
            field = page.get_by_role("textbox", name="Reader name")
            expect(field).to_be_focused()
            field.fill(name)
            field.press("Enter")
            expect(button(page, "Rename reader")).to_be_focused()

        with launch(pw, exe, env) as (page, _):
            page.get_by_role("tab", name="Settings").press("Enter")
            button(page, "Light").press("Enter")
            select = open_reader(page)
            expect(select).to_be_enabled()
            model = select.locator("option:checked").inner_text()
            original_id = select.input_value()
            rename(page, "Travel Clara")
            expect(select.locator("option:checked")).to_have_text("Travel Clara · " + model)
            expect(page.get_by_role("group", name="Send from Library", exact=True)).to_contain_text("Travel Clara")
        assert reader_state(dbpath) == initial
        env["OKUU_KOBO_MOUNTS"] = os.pathsep.join(map(str, (second, first)))
        with launch(pw, exe, env) as (page, _):
            page.get_by_role("tab", name="Settings").press("Enter")
            button(page, "Dark").press("Enter")
            select = open_reader(page)
            expect(select.locator("option")).to_have_count(2)
            select.select_option(label=model)
            other_id = select.input_value()
            assert other_id != original_id
            rename(page, "Desk Clara")
            select.select_option(original_id)
            region = page.get_by_role("region", name="Books on this reader")
            button(region, "Suggestions").press("Enter")
            region.get_by_role("button", name=re.compile(r"^Organization suggestions")).press("Enter")
            button(region, "Check opening pages").press("Enter")
            group = button(region, "Review group Moon Garden")
            expect(group).to_be_enabled(timeout=90000)
            group.press("Enter")
            review = region.get_by_role("region", name="Review changes")
            expect(review.get_by_text("Opening page 2 · image text (OCR) · Moon Garden")).to_have_count(2)
            button(review, "Cancel review").press("Enter")
            expect(group).to_be_focused()
            assert reader_state(dbpath) == initial
            group.press("Enter")
            button(review, "Apply on Kobo").press("Enter")
            expect(region.get_by_text("2 books updated on the Kobo.", exact=False)).to_be_visible()
            button(region, "Series").press("Enter")
            expect(button(region, "Open Moon Garden, 2 books")).to_be_visible()
        with launch(pw, exe, env) as (page, _):
            select = open_reader(page)
            expect(select.locator("option")).to_have_count(2)
            select.select_option(original_id)
            expect(select.locator("option:checked")).to_have_text("Travel Clara · " + model)
            button(page, "Open Moon Garden, 2 books").press("Enter")
            expect(page.get_by_role("list", name="Reader books").locator("strong")).to_have_text(["Moon Garden · Ch. 1", "Moon Garden · Ch. 2"])
            select.select_option(other_id)
            expect(select.locator("option:checked")).to_have_text("Desk Clara · " + model)
            expect(button(page, "Rename reader")).to_be_enabled()
            button(page, "Rename reader").press("Enter")
            field = page.get_by_role("textbox", name="Reader name")
            field.fill("Discard me")
            field.press("Escape")
            expect(select.locator("option:checked")).to_have_text("Desk Clara · " + model)
            rename(page, "")
            expect(select.locator("option:checked")).to_have_text(model)
        with closing(sqlite3.connect(dbpath)) as db:
            rows = db.execute("SELECT Title, SeriesNumber FROM content WHERE Series='Moon Garden' ORDER BY SeriesNumberFloat").fetchall()
            assert rows == [("Moon Garden · Ch. 1", "1"), ("Moon Garden · Ch. 2", "2")]
        after = reader_state(dbpath)
        assert after[1][1:] == initial[1][1:], "Bookmarks or collection memberships changed"
        assert [r[3:] for r in after[1][0]] == [r[3:] for r in initial[1][0]], "Reading status, percentage or author changed"
        for key, title in initial[0].items():
            if title not in ("Ch.1", "Ch.2"):
                assert after[0][key] == title
        assert files() == original_files
        assert reader_state(other) == untouched
        print("Two same-model readers kept independent names after reconnect and restart. "
              "An OCR group was previewed, canceled and approved; only the two intended books changed.", flush=True)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("exe", type=Path)
    parser.add_argument("--screenshots", type=Path)
    args = parser.parse_args()
    verify(args.exe.resolve(strict=True), args.screenshots)
    verify_names_and_groups(args.exe.resolve(strict=True))
