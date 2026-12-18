"""Exercise stationary Library selection and review a two-book transfer on a simulated Kobo."""

import argparse
import os
import re
from pathlib import Path

from playwright.sync_api import expect, sync_playwright
from test_library_beta import book_path, source
from test_reader_views import fixture, snapshots
from test_windows_installer import choose_archive, disposable_profile, launch


def set_theme(page, theme):
    page.get_by_role("tab", name="Settings").press("Enter")
    page.get_by_role("button", name=theme, exact=True).press("Enter")
    page.get_by_role("tab", name="Library").press("Enter")


def select_in_place(page, checkbox):
    action = page.get_by_role("button", name=re.compile("^Convert selected volumes"))
    expect(action).to_be_disabled()
    checkbox.focus()
    before = [el.bounding_box() for el in (action, checkbox)]
    for count in (1, 0):
        checkbox.press("Space")
        expect(action).to_have_text(f"Convert selected volumes ({count})")
        assert action.is_enabled() == bool(count)
        for el, old in zip((action, checkbox), before):
            rect = el.bounding_box()
            assert all(abs(rect[k] - old[k]) < 1 for k in ("x", "y", "width", "height")), (rect, old)


def check_layout(page, shots):
    books = page.get_by_role("region", name="Books on this computer")
    preview = page.get_by_role("region", name="Page preview")
    details = page.get_by_role("region", name="Book details")
    for width, theme in ((1440, "Light"), (680, "Dark"), (1120, "Dark")):
        page.set_viewport_size({"width": width, "height": 900})
        set_theme(page, theme)
        page.evaluate("document.fonts.ready")
        select_in_place(page, books.get_by_role("checkbox", name=re.compile("^Select volume")))
        box, editor, panel = [el.bounding_box() for el in (books, details, preview)]
        gap = panel["y"] - box["y"] - box["height"]
        assert 0 <= gap <= 20, gap
        if width >= 1120:
            assert abs(box["y"] - editor["y"]) < 1 and editor["x"] >= box["x"] + box["width"]
        else:
            assert editor["y"] >= panel["y"] + panel["height"]
        assert page.evaluate("document.documentElement.scrollWidth <= innerWidth")
        expect(preview).to_contain_text("Ink Study.cbz")
        if shots:
            page.evaluate("window.scrollTo(0, 0)")
            page.screenshot(path=shots/f"library-{width}-{theme.lower()}.png")
        books.get_by_role("button", name="Series grid").press("Enter")
        books.get_by_role("button", name="Browse Ink Study").press("Enter")
        select_in_place(page, books.get_by_role("checkbox", name=re.compile("^Select volume")))
        books.get_by_role("button", name="List", exact=True).press("Enter")
        print(f"{theme} at {width}px: list and grid hold their positions. Preview gap {gap:g}px.", flush=True)


def verify(exe, root, shots):
    reader = root/"reader"
    fixture(reader)
    original = snapshots(reader)
    profile = root/"profile"
    local, roaming = profile/"AppData/Local", profile/"AppData/Roaming"
    local.mkdir(parents=True)
    roaming.mkdir(parents=True)
    env = dict(os.environ, USERPROFILE=str(profile), APPDATA=str(roaming), LOCALAPPDATA=str(local),
               WEBVIEW2_USER_DATA_FOLDER=str(root/"web"), OKUU_KOBO_MOUNTS=str(reader))
    errors = []
    with sync_playwright() as pw:
        with launch(pw, exe, env) as (page, pid):
            page.on("pageerror", lambda error: errors.append(str(error)))
            page.on("console", lambda msg: errors.append(msg.text) if msg.type == "error" else None)
            assert page.title() == "OkuuManga" and page.url.startswith("http://tauri.localhost/")
            for title, tone in [("Ink Study", 48), ("Bridge", 188)]:
                book = root/(title+".cbz")
                source(book, title, tone, artwork=True)
                page.get_by_role("button", name=re.compile("Import CBZ")).press("Enter")
                choose_archive(pid, book)
                row = page.get_by_role("row").filter(has_text=title)
                expect(row).to_be_visible()
                if title == "Ink Study":
                    check_layout(page, shots)
            page.get_by_role("button", name="Series grid").press("Enter")
            covers = {}
            for title in ("Ink Study", "Bridge"):
                image = page.get_by_role("button", name="Browse "+title).get_by_role("img", name=title+" cover")
                expect(image).to_be_visible()
                covers[title] = image.get_attribute("src")
            assert len(set(covers.values())) == 2

            for theme in ("Light", "Dark"):
                set_theme(page, theme)
                page.get_by_role("tab", name="My Reader").press("Enter")
                sync = page.get_by_role("group", name="Send from Library", exact=True)
                tiles = sync.get_by_role("group", name="Library volumes to send")
                expect(tiles.get_by_role("checkbox")).to_have_count(2)
                titles = {}
                for title, thumb in covers.items():
                    check = tiles.get_by_role("checkbox", name=re.compile(title))
                    titles[title] = check.get_attribute("aria-label")
                    check.focus()
                    expect(check.locator("..").locator("img")).to_have_attribute("src", thumb)
                    check.press("Space")
                selected = sync.get_by_role("list", name="Selected volumes")
                expect(selected.get_by_role("listitem")).to_have_count(2)
                action = sync.get_by_role("button", name="Preview sync", exact=True)
                expect(action).to_have_accessible_description(re.compile("how much space"))
                tooltip = sync.get_by_role("tooltip")
                action.focus()
                expect(tooltip).to_contain_text("how much space")
                action.press("Escape")
                expect(tooltip).to_have_count(0)
                help_button = sync.get_by_role("button", name="About metadata repair")
                help_button.press("Enter")
                expect(tooltip).to_contain_text("backs up the reader database")
                rect = tooltip.bounding_box()
                assert rect["x"] >= 0 and rect["x"] + rect["width"] <= page.viewport_size["width"]
                help_button.press("Escape")
                expect(tooltip).to_have_count(0)
                action.press("Enter")
                plan = sync.get_by_role("region", name="Sync preview")
                expect(plan.get_by_role("listitem")).to_have_count(2)
                tiles.get_by_role("checkbox", name=titles["Bridge"], exact=True).press("Space")
                expect(plan).to_have_count(0)
                expect(selected.get_by_role("listitem")).to_have_text([titles["Ink Study"]])
                action.press("Enter")
                expect(plan.get_by_role("listitem")).to_have_count(1)
                expect(plan.get_by_role("listitem")).to_contain_text(titles["Ink Study"])
                assert snapshots(reader) == original, "Review wrote to the reader"
                if shots:
                    sync.screenshot(path=shots/f"send-from-library-{theme.lower()}.png")
                if theme == "Dark":
                    plan.get_by_role("button", name="Apply reviewed sync", exact=True).press("Enter")
                    expect(sync.get_by_text("Transfer complete.", exact=False)).to_be_visible(timeout=30000)
                    expect(sync.get_by_role("region", name="Books previously sent")).to_contain_text("Copied — eject to import")
                else:
                    tiles.get_by_role("checkbox", name=titles["Ink Study"], exact=True).press("Space")
                    expect(plan).to_have_count(0)
            db, = roaming.glob("app.okuumanga.desktop*/library.sqlite")
            sent, = (reader/"OkuuManga").rglob("*.kepub.epub")
            assert sent.read_bytes() == book_path(db, "Ink Study").read_bytes()
            after = snapshots(reader)
            del after[sent.relative_to(reader)]
            assert after == original, "Apply changed another file"
        with launch(pw, exe, env) as (page, _):
            page.get_by_role("tab", name="My Reader").press("Enter")
            sync = page.get_by_role("group", name="Send from Library", exact=True)
            history = sync.get_by_role("region", name="Books previously sent")
            expect(history.get_by_role("listitem")).to_have_count(1)
            expect(history.get_by_role("listitem")).to_contain_text(titles["Ink Study"])
            expect(history).to_contain_text("Copied — eject to import")
            # Leave the length unchanged and force a distinct stamp, even on a coarse file system.
            stamp = sent.stat().st_mtime - 60
            with sent.open("r+b") as copy:
                copy.write(b"XX")
            os.utime(sent, (stamp, stamp))
            page.get_by_role("button", name="Refresh readers").press("Enter")
            expect(history).to_contain_text("File changed outside OkuuManga", timeout=15000)
            expect(sync.get_by_role("button", name="Preview sync", exact=True)).to_be_disabled()
            expect(sync.get_by_text("No volumes selected", exact=True)).to_be_visible()
            assert not errors, errors
    print("Both themes showed the two correct covers, help, and the selected titles. Only the reviewed book was sent and appeared in history after restart.", flush=True)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("binary", type=Path)
    parser.add_argument("--screenshots", type=Path)
    args = parser.parse_args()
    if args.screenshots:
        args.screenshots.mkdir(parents=True, exist_ok=True)
    with disposable_profile("okuu-library-transfer-ui-") as scratch:
        verify(args.binary.resolve(strict=True), scratch, args.screenshots)
