"""Test native collections, scoped undo and author review in the packaged Windows app."""

import argparse
from contextlib import closing
from hashlib import sha256
from io import BytesIO
import os
from pathlib import Path
import sqlite3
from urllib.parse import quote
from zipfile import ZipFile

from PIL import Image, ImageDraw, ImageFont
from playwright.sync_api import expect, sync_playwright

from test_reader_views import disposable_profile, fixture, picture, snapshots
from test_windows_installer import launch


TITLES = ("Blue Window", "Quiet Garden", "Corner Shop", "Distant Bell",
          "Green Bridge", "Long Summer", "Small Hours", "Spring Frost")
AUTHOR = "Mira Lane"


def add_standalones(reader, db):
    db.executescript("""
        ALTER TABLE content ADD COLUMN Attribution TEXT;
        CREATE TABLE Shelf(Id TEXT PRIMARY KEY, InternalName TEXT, Name TEXT, Type TEXT,
            CreationDate TEXT, LastModified TEXT, _IsDeleted BOOL, _IsVisible BOOL, _IsSynced BOOL);
        CREATE TABLE ShelfContent(ShelfName TEXT, ContentId TEXT, DateModified TEXT,
            _IsDeleted BOOL, _IsSynced BOOL, PRIMARY KEY(ShelfName,ContentId));
        UPDATE content SET Series='Paper Satellites', SeriesNumber='1.5', Attribution='Other Writer'
            WHERE Title='001 - Paper Satellites Vol.1';
    """)
    folder = reader / "Books" / AUTHOR
    folder.mkdir()
    font = ImageFont.truetype(str(Path(os.environ["WINDIR"]) / "Fonts/arialbd.ttf"), 42)
    for index, title in enumerate(TITLES):
        path = folder / (title + ".epub")
        key = "file:///mnt/onboard/" + quote(path.relative_to(reader).as_posix())
        art = Image.open(BytesIO(picture(("Moon Garden", "Red Harbor", "Paper Satellites")[index % 3], 1)))
        draw = ImageDraw.Draw(art)
        draw.rectangle((35, 630, 565, 765), fill="#eee7d5")
        draw.text((45, 650), title, font=font, fill="#21232a")
        cover = BytesIO()
        art.save(cover, "PNG")
        with ZipFile(path, "w") as archive:
            archive.writestr("META-INF/container.xml",
                             '<container><rootfiles><rootfile full-path="book.opf"/></rootfiles></container>')
            archive.writestr("book.opf", f"""<package><metadata><title>{title}</title>
                <creator>{AUTHOR}</creator></metadata><manifest>
                <item id="art" href="art.png" media-type="image/png" properties="cover-image"/>
                <item id="page" href="book.xhtml" media-type="application/xhtml+xml"/>
                </manifest><spine><itemref idref="page"/></spine></package>""")
            archive.writestr("book.xhtml", f"""<html><body><h1>{title}</h1>
                <span role="doc-pagebreak"/><p>Written by {AUTHOR}</p></body></html>""")
            archive.writestr("art.png", cover.getvalue())
        db.execute("""INSERT INTO content(ContentID, ContentType, Title, ReadStatus, ___PercentRead,
                      IsDownloaded, Attribution) VALUES(?,6,?,1,37.5,1,?)""",
                   (key, title, "KCC" if index < 2 else AUTHOR))
        db.execute("INSERT INTO Bookmark VALUES(?, 'page-2')", (key,))


def enter_reader(page, theme, layout, panel="Collections"):
    selected = page.locator('[role="tab"][aria-selected="true"]')
    selected.focus()
    expect(selected).to_be_focused()
    selected.press("End")
    expect(page.get_by_role("tab", name="Settings")).to_have_attribute("aria-selected", "true")
    page.get_by_role("button", name=theme, exact=True).press("Enter")
    page.get_by_role("tab", name="My Reader").press("Enter")
    region = page.get_by_role("region", name="Books on this reader")
    press(region, layout)
    expect(region.get_by_role("button", name=layout, exact=True)).to_have_attribute("aria-pressed", "true")
    expect(page.get_by_role("button", name="Eject reader")).to_have_count(0)
    if panel == "Collections":
        open_collection_editor(region)
    else:
        show_suggestions(region)
        press(region, panel)
    return region


def press(region, name):
    control = region.get_by_role("button", name=name, exact=True)
    expect(control).to_be_enabled()
    control.press("Enter")


def show_suggestions(region):
    toggle = region.get_by_role("button", name="Suggestions", exact=True)
    if toggle.get_attribute("aria-expanded") != "true":
        toggle.press("Enter")


def open_collection_editor(region):
    press(region, "Collections")
    press(region, "Manage collections")
    expect(region.get_by_role("combobox", name="Collection", exact=True)).to_be_enabled()


def members(catalog, name):
    with closing(sqlite3.connect(catalog)) as db:
        return {title for title, in db.execute("""
            SELECT c.Title FROM ShelfContent sc JOIN content c ON c.ContentID=sc.ContentId
            WHERE sc.ShelfName=? AND lower(CAST(sc._IsDeleted AS TEXT)) IN ('false','0')""", (name,))}


def create_collection(page, region, name, catalog, shot):
    selector = region.get_by_role("combobox", name="Collection", exact=True)
    selector.press("Home")
    region.get_by_role("textbox", name="Collection name", exact=True).fill(name)
    search = region.get_by_role("textbox", name="Find books for collection")
    choices = region.get_by_role("list", name="Collection book selection")
    for title in TITLES[:2]:
        search.fill(title)
        choices.get_by_role("checkbox", name=title, exact=True).press("Space")
    search.fill(AUTHOR)
    expect(choices.get_by_role("checkbox")).to_have_count(8)
    for title in TITLES[2:]:
        choices.get_by_role("checkbox", name=title, exact=True).press("Space")
    expect(region.get_by_text("8 selected · 8 matching books")).to_be_visible()
    initial_layout = region.locator(".reader-layout button[aria-pressed='true']").inner_text().strip()
    other_layout = "List" if initial_layout == "Grid" else "Grid"
    for layout in (other_layout, initial_layout):
        press(region, layout)
        expect(choices.get_by_role("checkbox", checked=True)).to_have_count(8)
    page.wait_for_function("""() => {
        const images = [...document.querySelectorAll('.collection-picks img')];
        return images.length === 8 && new Set(images.map(i => i.src)).size === 8 &&
          images.every(i => i.complete && i.naturalWidth > 0 && i.src.startsWith('data:image/jpeg;'));
    }""")
    assert page.evaluate("document.documentElement.scrollWidth <= innerWidth")
    if shot:
        region.locator(".reader-tool-body").filter(has=page.get_by_role("combobox", name="Collection", exact=True)).screenshot(path=shot)
    for save in (False, True):
        press(region, "Preview membership")
        review = region.get_by_role("region", name="Review collection membership")
        expect(review.get_by_role("heading", name="Review collection membership")).to_be_focused()
        expect(review.get_by_role("heading", name="Add (8)")).to_be_visible()
        assert set(review.get_by_role("listitem").all_text_contents()) == set(TITLES)
        assert not members(catalog, name)
        if save:
            press(review, "Save collection")
            expect(region.get_by_text(f"Saved “{name}” on the Kobo.")).to_be_visible()
        else:
            press(review, "Cancel membership review")
            expect(selector).to_be_focused()
    assert members(catalog, name) == set(TITLES)


def check_stale_review(region, catalog, name, book_id, unrelated):
    open_collection_editor(region)
    select = region.get_by_role("combobox", name="Collection", exact=True)
    select.select_option(label=name + " (1)")
    region.get_by_role("checkbox", name="Show selected books only").press("Space")
    region.get_by_role("textbox", name="Find books for collection").fill(TITLES[0])
    region.get_by_role("checkbox", name=TITLES[0], exact=True).press("Space")
    press(region, "Preview membership")
    review = region.get_by_role("region", name="Review collection membership")
    expect(review.get_by_role("heading", name="Add (1)")).to_be_visible()
    with closing(sqlite3.connect(catalog)) as db, db:
        assert db.execute("""UPDATE ShelfContent SET _IsDeleted='false',DateModified='later'
            WHERE ShelfName=? AND ContentId=?""", (name, book_id)).rowcount == 1
    press(review, "Save collection")
    expect(region.get_by_role("alert")).to_contain_text("Collection membership changed")
    press(region, "Reload collections")
    select.select_option(label=name + " (2)")
    expect(region.get_by_role("checkbox", name=TITLES[0], exact=True)).to_be_checked()
    assert members(catalog, name) == {unrelated, TITLES[0]}


def verify_author_suggestions(exe, env, catalog, keys, shots):
    panel = "Author collection suggestions"
    unrelated = "001 - Paper Satellites Vol.1"
    with closing(sqlite3.connect(catalog)) as db, db:
        db.execute("""UPDATE content SET SeriesNumber='02.50',SeriesNumberFloat=2.5,
            DateLastRead='2026-01-13T12:00:00Z' WHERE ContentID=?""", (keys[TITLES[2]],))
        db.execute("""UPDATE content SET ReadStatus=2,___PercentRead=100,SeriesNumber='0'
            WHERE ContentID=?""", (keys[TITLES[3]],))

    def book_records():
        with closing(sqlite3.connect(catalog)) as conn:
            return (conn.execute("SELECT * FROM content ORDER BY ContentID").fetchall(),
                    conn.execute("SELECT * FROM Bookmark ORDER BY VolumeID,position").fetchall())

    def other_links(changes):
        with closing(sqlite3.connect(catalog)) as conn:
            return [row for row in conn.execute("SELECT * FROM ShelfContent ORDER BY ShelfName,ContentId")
                    if row[0] != AUTHOR or row[1] not in changes]

    def compare_titles(browser_list, titles):
        if titles:
            assert set(browser_list.get_by_role("listitem").all_inner_texts()) == set(titles)
        else:
            expect(browser_list).to_have_count(0)

    errors = []
    reader = catalog.parent.parent
    files = {p: sha256(p.read_bytes()).digest() for p in (reader / "Books").rglob("*") if p.is_file()}
    backups = Path(env["APPDATA"])
    initial_backups = set(backups.glob("*/library.kobo/*/backups/*.sqlite"))
    with sync_playwright() as pw:
        for theme, layout, width in (("Light", "List", 690), ("Dark", "Grid", 1100)):
            updating = theme == "Dark"
            existing = TITLES[:2] if updating else ()
            missing = TITLES[len(existing):]
            if updating:
                # Model a separate reading session between app launches, including a shelf change.
                with closing(sqlite3.connect(catalog)) as db, db:
                    db.executemany("UPDATE ShelfContent SET _IsDeleted='true' WHERE ShelfName=? AND ContentId=?",
                                   [(AUTHOR, keys[title]) for title in missing])
                    db.execute("INSERT INTO ShelfContent VALUES(?,?,'independent','false','true')",
                               (AUTHOR, keys[unrelated]))
            before = book_records()
            additions = {keys[title] for title in missing}
            protected = other_links(additions)
            original_members = set(existing) | ({unrelated} if updating else set())
            with launch(pw, exe, env) as (page, _):
                page.on("pageerror", lambda e: errors.append(str(e)))
                page.on("console", lambda m: errors.append(m.text) if m.type in ("error", "warning") else None)
                assert page.url.startswith("http://tauri.localhost/") and page.title() == "OkuuManga"
                page.set_viewport_size({"width": width, "height": 850})
                region = enter_reader(page, theme, layout, panel)
                group = region.locator("#author-collection-tools")
                expect(group.get_by_role("heading", name=AUTHOR, exact=True)).to_be_visible()
                expect(group.get_by_text("Existing collection" if updating else "New collection", exact=True)).to_be_visible()
                expect(group.get_by_role("heading", name=f"Missing from collection ({len(missing)})")).to_be_visible()
                for mode in ("List", "Grid", layout):
                    press(region, mode)
                    compare_titles(group.get_by_role("list", name="Missing from collection"), missing)
                    compare_titles(group.get_by_role("list", name="Already collected"), existing)
                page.wait_for_function("""() => {
                    const images = [...document.querySelectorAll('#author-collection-tools img')];
                    return images.length === 8 && new Set(images.map(i => i.src)).size === 8 &&
                      images.every(i => i.complete && i.naturalWidth && i.src.startsWith('data:image/jpeg;'));
                }""")
                assert page.evaluate("document.documentElement.scrollWidth <= innerWidth")
                expect(page.locator("vite-error-overlay")).to_have_count(0)
                press(group, "Review additions")
                expect(group.get_by_role("heading", name="Review additions to " + AUTHOR)).to_be_focused()
                if shots:
                    group.screenshot(path=shots / f"author-suggestion-{theme.lower()}-{layout.lower()}.png")
                press(group, "Cancel review")
                expect(group.get_by_role("button", name="Review additions")).to_be_focused()
                assert members(catalog, AUTHOR) == original_members and book_records() == before
                press(group, "Review additions")
                if updating:
                    expect(group.get_by_role("button", name="Approve additions")).to_be_enabled()
                    with closing(sqlite3.connect(catalog)) as db, db:
                        db.execute("UPDATE content SET Attribution='Different Writer' WHERE ContentID=?", (keys[missing[-1]],))
                    press(group, "Approve additions")
                    expect(region.get_by_role("alert")).to_contain_text("author or series changed")
                    assert members(catalog, AUTHOR) == original_members
                    with closing(sqlite3.connect(catalog)) as db, db:
                        db.execute("UPDATE content SET Attribution=? WHERE ContentID=?", (AUTHOR, keys[missing[-1]]))
                    press(region, "Reload suggestions")
                    press(group, "Review additions")
                    expect(group.get_by_role("button", name="Approve additions")).to_be_enabled()
                    with closing(sqlite3.connect(catalog)) as db, db:
                        db.execute("""UPDATE content SET ___PercentRead=68.75,DateLastRead='2026-01-14T10:00:00Z'
                                      WHERE ContentID=?""", (keys[missing[0]],))
                        db.execute("UPDATE Bookmark SET position='page-26' WHERE VolumeID=?", (keys[missing[0]],))
                    before = book_records()
                press(group, "Approve additions")
                expect(region.get_by_text(f"Added {len(missing)} books to “{AUTHOR}” on the Kobo.")).to_be_visible()
                expect(group.get_by_text("No author collections need additions.", exact=False)).to_be_visible()
                expect(region.get_by_role("button", name=panel)).to_be_focused()
                expect(group.get_by_role("button", name="Approve additions")).to_have_count(0)
            assert book_records() == before
            assert other_links(additions) == protected
            assert members(catalog, AUTHOR) == original_members | set(missing)
            print(f"Passed {theme} author suggestions: {len(existing)} collected and {len(missing)} approved. "
                  "All content and bookmark rows matched after reopening.", flush=True)
        with launch(pw, exe, env) as (page, _):
            region = enter_reader(page, "Dark", "List", panel)
            expect(region.get_by_text("No author collections need additions.", exact=False)).to_be_visible()
            open_collection_editor(region)
            region.get_by_role("combobox", name="Collection", exact=True).select_option(label=AUTHOR + " (9)")
            expect(region.get_by_role("list", name="Collection book selection").get_by_role("checkbox", checked=True)).to_have_count(9)
    assert not errors, errors
    assert all(p.is_file() and sha256(p.read_bytes()).digest() == digest for p, digest in files.items())
    assert {p for p in (reader / "Books").rglob("*") if p.is_file()} == set(files)
    created = set(backups.glob("*/library.kobo/*/backups/*.sqlite")) - initial_backups
    assert len(created) == 2
    for path in [catalog, *created]:
        with closing(sqlite3.connect(path)) as db:
            assert db.execute("PRAGMA integrity_check").fetchone() == ("ok",)


def verify_installed_transfer(exe, env, reader, converted):
    """Use the installed app, its existing library and a disposable Clara BW."""
    def preview(page):
        page.get_by_role("tab", name="My Reader").press("Enter")
        selected = page.get_by_role("combobox", name="Connected reader").locator("option:checked")
        expect(selected).to_contain_text("Kobo Clara BW")
        sync = page.get_by_role("group", name="Send from Library", exact=True)
        sample = sync.get_by_role("group", name="Library volumes to send").get_by_role("checkbox")
        expect(sample).to_have_count(1)
        sample.check()
        start = sync.get_by_role("button", name="Preview sync")
        expect(start).to_be_enabled()
        start.press("Enter")
        plan = sync.get_by_role("region", name="Sync preview")
        expect(plan).to_be_visible()
        return sync, plan

    original = snapshots(reader)
    with sync_playwright() as pw:
        with launch(pw, exe, env) as (page, _):
            sync, plan = preview(page)
            expect(plan.get_by_role("heading", name="Send to Kobo")).to_be_visible()
            expect(plan.get_by_role("listitem")).to_have_count(1)
            reviewed_path = plan.locator(".item-sub").inner_text()
            assert snapshots(reader) == original, "Preview changed the reader"
            approve = plan.get_by_role("button", name="Apply reviewed sync")
            expect(approve).to_be_enabled()
            approve.press("Enter")
            expect(sync.get_by_text("Transfer complete.", exact=False)).to_be_visible(timeout=30000)
        sent, = (reader / "OkuuManga").rglob("*.kepub.epub")
        assert sent.relative_to(reader).as_posix() == reviewed_path
        after = snapshots(reader)
        assert after.pop(sent.relative_to(reader)) == sha256(converted.read_bytes()).digest()
        assert after == original, "The transfer changed another reader file"

        # Model the reader indexing the transfer and saving a bookmark while disconnected.
        content_id = "file:///mnt/onboard/" + reviewed_path
        catalog = reader / ".kobo/KoboReader.sqlite"
        with closing(sqlite3.connect(catalog)) as db, db:
            db.execute("""INSERT INTO content(ContentID,ContentType,Title,ReadStatus,___PercentRead,IsDownloaded)
                          VALUES(?,6,'Installer Sample',0,0,1)""", (content_id,))
            db.execute("INSERT INTO Bookmark(VolumeID,position) VALUES(?,'page-4')", (content_id,))
        with launch(pw, exe, env) as (page, _):
            sync, plan = preview(page)
            history = sync.get_by_role("region", name="Books previously sent")
            expect(history.get_by_text("Installer Sample · In reader library · 0% read")).to_be_visible()
            expect(sync.get_by_text("Previously sent", exact=True)).to_be_visible()
            expect(plan.get_by_text("These books are up to date.")).to_be_visible()
        with closing(sqlite3.connect(catalog)) as db, db:
            db.execute("UPDATE content SET ReadStatus=1,___PercentRead=62.5 WHERE ContentID=?", (content_id,))
        indexed = snapshots(reader)
        with launch(pw, exe, env) as (page, _):
            sync, plan = preview(page)
            expect(sync.get_by_text("Installer Sample · Reading · 62.5% read", exact=True)).to_be_visible()
            expect(plan.get_by_text("These books are up to date.")).to_be_visible()
            expect(plan.get_by_role("button", name="Apply reviewed sync")).to_be_disabled()
        assert snapshots(reader) == indexed, "Reconnect changed the indexed book or its bookmark"
    print("The installed app sent one byte-identical KEPUB, reopened the simulated Kobo at 62.5% "
          "and preserved its bookmark. A repeat preview scheduled no changes.", flush=True)


def verify_series_authors(exe, env, root):
    for theme, layout in (("Light", "Grid"), ("Dark", "List")):
        reader = root / ("chapters-" + theme)
        fixture(reader)
        catalog = reader / ".kobo/KoboReader.sqlite"
        bodies = [
            "<h1>Tide</h1><p>by Mira Lane</p><p>by buying a copy of the original work</p>",
            "<h1>Tide</h1><p>BY THE WAY,</p>",
            "<h1>Tide</h1>",
            "<h1>Different Work</h1>",
            "<h1>Tide (one-shot)</h1><p>by Guest Writer</p>",
            "<h1>Tide</h1><p>Story by Mira Lane</p><p>Art by Other Artist</p>",
        ]
        with closing(sqlite3.connect(catalog)) as db, db:
            db.execute("ALTER TABLE content ADD COLUMN Attribution TEXT")
            for n, body in enumerate(bodies, 1):
                path = reader / "Books" / f"Tide-{n}.epub"
                with ZipFile(path, "w") as book:
                    book.writestr("META-INF/container.xml", '<container><rootfiles><rootfile full-path="book.opf"/></rootfiles></container>')
                    book.writestr("book.opf", '<package><metadata><creator>KCC</creator></metadata><manifest><item id="p" href="p.xhtml" media-type="application/xhtml+xml"/></manifest><spine><itemref idref="p"/></spine></package>')
                    book.writestr("p.xhtml", "<html><body>" + body + "</body></html>")
                key = "file:///mnt/onboard/Books/" + path.name
                db.execute("""INSERT INTO content(ContentID,ContentType,Title,Series,SeriesNumber,Attribution,
                    ReadStatus,___PercentRead,IsDownloaded) VALUES(?,6,?,'Tide',?,'KCC',1,37.5,1)""",
                    (key, f"Tide · Ch. {n}", str(n)))
                db.execute("INSERT INTO Bookmark VALUES(?,'page-3')", (key,))
        stable = "SELECT ContentID,Title,Series,SeriesNumber,ReadStatus,___PercentRead FROM content ORDER BY ContentID"
        with closing(sqlite3.connect(catalog)) as db:
            before = db.execute(stable).fetchall()
            bookmarks = db.execute("SELECT * FROM Bookmark ORDER BY VolumeID").fetchall()
        test_env = dict(env, OKUU_KOBO_MOUNTS=str(reader))
        with sync_playwright() as pw:
            with launch(pw, exe, test_env) as (page, _):
                region = enter_reader(page, theme, layout, "Review authors (6)")
                press(region, "Inspect author evidence")
                expect(region.get_by_role("textbox", name="Author name")).to_have_value("Mira Lane")
                press(region, "Save reviewed author")
                expect(region.get_by_role("button", name="Review authors (5)")).to_be_focused()
            with launch(pw, exe, test_env) as (page, _):
                region = enter_reader(page, theme, layout, "Review authors (5)")
                press(region, "Inspect author evidence")
                expect(region.get_by_text("Matching chapter credited on this reader", exact=False)).to_be_visible()
                press(region, "Preview matching chapters")
                heading = region.get_by_role("heading", name="Matching chapters in Tide")
                expect(heading).to_be_focused()
                region.get_by_text("Review individually (3)", exact=True).press("Enter")
                expect(region.get_by_text("Tide · Ch. 4 ·", exact=False)).to_be_visible()
                press(region, "Back to author evidence")
                press(region, "Preview matching chapters")
                press(region, "Save 2 reviewed credits")
                expect(region.get_by_text("Saved 2 author credits", exact=False)).to_be_visible()
        with closing(sqlite3.connect(catalog)) as db:
            assert db.execute(stable).fetchall() == before
            assert db.execute("SELECT * FROM Bookmark ORDER BY VolumeID").fetchall() == bookmarks
            assert [row[0] for row in db.execute("SELECT Attribution FROM content WHERE Series='Tide' ORDER BY SeriesNumber")] == [AUTHOR] * 3 + ["KCC"] * 3
        print(f"Passed {theme} keyboard review, reuse after restart, exceptions and atomic chapter credits.", flush=True)


def verify(exe, shots):
    with disposable_profile() as root:
        reader = root / "reader"
        fixture(reader)
        catalog = reader / ".kobo/KoboReader.sqlite"
        with closing(sqlite3.connect(catalog)) as db, db:
            add_standalones(reader, db)
            stable = "SELECT ContentID,Title,Series,SeriesNumber,ReadStatus FROM content ORDER BY ContentID"
            books_before = db.execute(stable).fetchall()
            keys = {title: key for key, title, *_ in books_before}
        books = reader / "Books"
        def book_hashes():
            return {p.relative_to(books): sha256(p.read_bytes()).digest() for p in books.rglob("*") if p.is_file()}
        original_files = book_hashes()
        profile = root / "profile"
        local, roaming = profile / "AppData/Local", profile / "AppData/Roaming"
        for folder in (local, roaming):
            folder.mkdir(parents=True)
        env = dict(os.environ, USERPROFILE=str(profile), APPDATA=str(roaming), LOCALAPPDATA=str(local),
                   WEBVIEW2_USER_DATA_FOLDER=str(root / "webview"), OKUU_KOBO_MOUNTS=str(reader))
        if shots:
            shots.mkdir(parents=True, exist_ok=True)
        errors = []
        def listen(page):
            page.on("pageerror", lambda e: errors.append(str(e)))
            page.on("console", lambda m: errors.append(m.text) if m.type == "error" else None)
        with sync_playwright() as pw:
            for index, (theme, layout) in enumerate((("Light", "Grid"), ("Dark", "List"))):
                name = f"{AUTHOR} {theme}"
                unrelated = "001 - Paper Satellites Vol.1"
                with launch(pw, exe, env) as (page, _):
                    listen(page)
                    page.set_viewport_size({"width": 1100 if index == 0 else 720, "height": 850})
                    region = enter_reader(page, theme, layout)
                    shot = shots / f"{theme.lower()}-{layout.lower()}.png" if shots else None
                    create_collection(page, region, name, catalog, shot)
                # A later reading session and a separate addition must survive an app restart and undo.
                with closing(sqlite3.connect(catalog)) as db, db:
                    db.execute("UPDATE content SET ___PercentRead=72.5 WHERE ContentID=?", (keys[TITLES[index]],))
                    db.execute("UPDATE Bookmark SET position='page-19' WHERE VolumeID=?", (keys[TITLES[index]],))
                    db.execute("INSERT INTO ShelfContent VALUES(?,?,'later','false','true')", (name, keys[unrelated]))
                with launch(pw, exe, env) as (page, _):
                    listen(page)
                    region = enter_reader(page, theme, layout)
                    press(region, "Review undo for " + name)
                    review = region.get_by_role("region", name="Review collection membership")
                    expect(review.get_by_role("heading", name="Remove (8)")).to_be_visible()
                    assert set(review.get_by_role("listitem").all_text_contents()) == set(TITLES)
                    press(review, "Save collection")
                    expect(region.get_by_text(f"Saved “{name}” on the Kobo.")).to_be_visible()
                    assert members(catalog, name) == {unrelated}
                    show_suggestions(region)
                    press(region, f"Review authors ({2-index})")
                    region.get_by_role("combobox", name="Book to review").select_option(label=TITLES[index])
                    press(region, "Inspect author evidence")
                    evidence = region.get_by_role("region", name="Author evidence")
                    expect(evidence.get_by_role("heading", name="Author evidence")).to_be_focused()
                    expect(evidence.get_by_text("EPUB creator · " + AUTHOR, exact=True)).to_be_visible()
                    expect(evidence.get_by_text("Opening page 2", exact=False)).to_contain_text(AUTHOR)
                    expect(evidence.get_by_role("textbox", name="Author name")).to_have_value(AUTHOR)
                    press(evidence, "Cancel author review")
                    expect(region.get_by_role("button", name="Inspect author evidence")).to_be_focused()
                    with closing(sqlite3.connect(catalog)) as db:
                        assert db.execute("SELECT Attribution FROM content WHERE ContentID=?",
                                          (keys[TITLES[index]],)).fetchone() == ("KCC",)
                    press(region, "Inspect author evidence")
                    press(evidence, "Save reviewed author")
                    expect(region.get_by_text(f"Saved the author “{AUTHOR}” on the Kobo.")).to_be_visible()
                    expect(region.get_by_role("button", name=f"Review authors ({1-index})")).to_be_focused()
                    if index == 1:
                        check_stale_review(region, catalog, name, keys[TITLES[0]], unrelated)
                print(f"Passed {theme} {layout}, eight distinct covers, canceled review, native save, "
                      "restart, scoped undo and author evidence.", flush=True)
        assert not errors, errors
        assert book_hashes() == original_files
        with closing(sqlite3.connect(catalog)) as db:
            assert db.execute(stable).fetchall() == books_before
            assert db.execute("PRAGMA integrity_check").fetchone() == ("ok",)
            for title, in db.execute("SELECT Title FROM content"):
                updated = title in TITLES[:2]
                author = AUTHOR if title in TITLES else ("Other Writer" if title == unrelated else None)
                assert db.execute("""SELECT Attribution,___PercentRead,position FROM content
                    JOIN Bookmark ON ContentID=VolumeID WHERE Title=?""", (title,)).fetchone() == (
                    author, 72.5 if updated else 37.5, "page-19" if updated else "page-2")
        backups = list(roaming.glob("*/library.kobo/*/backups/*.sqlite"))
        assert len(backups) == 6, len(backups)
        for backup in backups:
            with closing(sqlite3.connect(backup)) as db:
                assert db.execute("PRAGMA integrity_check").fetchone() == ("ok",)
        print("Verified all 14 book files, titles, series, progress, bookmarks and six catalog backups.")
        verify_author_suggestions(exe, env, catalog, keys, shots)
        verify_series_authors(exe, env, root)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("exe", type=Path)
    parser.add_argument("--screenshots", type=Path)
    args = parser.parse_args()
    verify(args.exe.resolve(strict=True), args.screenshots)
