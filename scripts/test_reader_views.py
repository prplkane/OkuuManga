"""Exercise the packaged My Reader UI on Windows with an isolated, synthetic Kobo."""

import argparse
from hashlib import sha256
from io import BytesIO
import os
from pathlib import Path
import sqlite3
from urllib.parse import quote
from zipfile import ZipFile

from PIL import Image, ImageDraw, ImageFont
from playwright.sync_api import expect, sync_playwright

from test_windows_installer import disposable_profile, launch


def picture(series, number, title_page=False):
    size = (600, 800)
    paper, ink = "#eee7d5", "#21232a"
    accent = {"Moon Garden": "#be4f44", "Red Harbor": "#d95538", "Paper Satellites": "#528f99"}[series]
    image = Image.new("RGB", size, "white" if title_page else paper)
    draw = ImageDraw.Draw(image)
    fonts = Path(os.environ["WINDIR"]) / "Fonts"
    heading = ImageFont.truetype(str(fonts / "arialbd.ttf"), 70)
    if title_page:
        draw.text((36, 110), series, font=heading, fill="black")
    else:
        draw.rectangle((20, 20, 580, 780), outline=ink, width=7)
        draw.rectangle((38, 38, 562, 627), fill=accent, outline=ink, width=5)
        if series == "Paper Satellites":
            for x, y, radius in [(392, 190, 88), (191, 442, 113), (475, 490, 27)]:
                draw.ellipse((x-radius, y-radius, x+radius, y+radius), fill=paper, outline=ink, width=8)
                draw.arc((x-radius-32, y-20, x+radius+32, y+23), 4, 178, fill=ink, width=9)
        elif series == "Red Harbor":
            draw.ellipse((292, 85, 505, 298), fill=paper)
            for i in range(5):
                bottom = 627-i*34
                draw.polygon([(41, bottom), (223, bottom-116), (385, bottom-66), (559, bottom-175),
                              (559, bottom-143), (381, bottom-39), (221, bottom-90), (41, bottom+2)], fill=ink)
        else:
            draw.ellipse((106, 86, 506, 486), fill=paper, outline=ink, width=9)
            for offset in (0, 75, 146):
                draw.polygon([(41, 624-offset), (156, 392-offset), (231, 502-offset), (394, 346-offset),
                              (561, 527-offset), (561, 626-offset)], fill=ink if offset != 75 else accent)
        draw.text((42, 650), f"{number:02}", fill=ink, font=heading)
        if series != "Moon Garden":
            draw.text((152, 679), series, fill=ink,
                      font=ImageFont.truetype(str(fonts / "arialbd.ttf"), 38))
    data = BytesIO()
    image.save(data, "PNG")
    return data.getvalue()


def fixture(root):
    books, kobo = root / "Books", root / ".kobo"
    books.mkdir(parents=True)
    kobo.mkdir()
    (kobo / "version").write_text("N365-SYNTHETIC,0,4.45,0,0,00000000-0000-0000-0000-000000000391")
    catalog = kobo / "KoboReader.sqlite"
    with sqlite3.connect(catalog) as db:
        db.executescript("""
            CREATE TABLE dbversion(version INTEGER);
            INSERT INTO dbversion VALUES(176);
            CREATE TABLE content(ContentID TEXT, BookID TEXT, ContentType INTEGER, Title TEXT,
                Series TEXT, SeriesNumber TEXT, SeriesID TEXT, SeriesNumberFloat REAL,
                ReadStatus INTEGER, ___PercentRead REAL, IsDownloaded, DateLastRead TEXT);
            CREATE TABLE Bookmark(VolumeID TEXT, position TEXT);
        """)
        for series in ("Moon Garden", "Red Harbor", "Paper Satellites"):
            for number in (1, 2):
                title = f"Ch.{number}" if series == "Moon Garden" else f"{number:03} - {series} Vol.{number}"
                path = books / (title + ".cbz")
                with ZipFile(path, "w") as archive:
                    archive.writestr("01.png", picture(series, number))
                    archive.writestr("02.png", picture(series, number, title_page=True))
                key = "file:///mnt/onboard/" + quote("Books/" + path.name)
                db.execute("INSERT INTO content(ContentID,ContentType,Title,ReadStatus,___PercentRead,IsDownloaded) VALUES(?,6,?,1,37.5,1)", (key, title))
                db.execute("INSERT INTO Bookmark VALUES(?,'page-2')", (key,))
    db.close()


def snapshots(reader):
    return {p.relative_to(reader): sha256(p.read_bytes()).digest() for p in reader.rglob("*") if p.is_file()}



def verify(exe, shots):
    with disposable_profile() as root:
        reader = root / "reader"
        fixture(reader)
        before = snapshots(reader)
        profile = root / "profile"
        local, roaming = profile / "AppData/Local", profile / "AppData/Roaming"
        local.mkdir(parents=True)
        roaming.mkdir(parents=True)
        env = dict(os.environ, USERPROFILE=str(profile), APPDATA=str(roaming), LOCALAPPDATA=str(local),
                   WEBVIEW2_USER_DATA_FOLDER=str(root / "webview"), OKUU_KOBO_MOUNTS=str(reader))
        if shots:
            shots.mkdir(parents=True, exist_ok=True)
        with sync_playwright() as pw, launch(pw, exe, env) as (page, _):
            errors = []
            page.on("pageerror", lambda e: errors.append(str(e)))
            page.on("console", lambda m: errors.append(m.text) if m.type == "error" else None)
            for theme, width in (("Light", 1100), ("Dark", 680)):
                page.set_viewport_size({"width": width, "height": 850})
                page.get_by_role("tab", name="Settings").press("Enter")
                page.get_by_role("button", name=theme, exact=True).press("Enter")
                page.get_by_role("tab", name="My Reader").press("Enter")
                region = page.get_by_role("region", name="Books on this reader")
                if theme == "Dark":
                    expect(region.get_by_role("button", name="Organization suggestions (3)")).to_have_attribute("aria-expanded", "true")
                    page.get_by_role("button", name="Refresh readers").press("Enter")
                # A fresh profile opens in Grid, and the previous pass also ends on Grid.
                expect(region.get_by_role("button", name="Grid", exact=True)).to_have_attribute("aria-pressed", "true")
                region.get_by_role("button", name="Suggestions", exact=True).press("Enter")
                region.get_by_text("Organization suggestions (2)").press("Enter")
                region.get_by_role("button", name="Check opening pages").press("Enter")
                expect(region.get_by_text("Organization suggestions (3)")).to_be_visible(timeout=90000)
                expect(region.get_by_text("Checked 2 books.", exact=True)).to_be_visible()
                groups = region.get_by_role("list", name="Suggested groups")
                books = region.get_by_role("list", name="Reader books")
                for mode in ("List", "Grid"):
                    button = region.get_by_role("button", name=mode, exact=True)
                    button.press("Enter")
                    expect(button).to_be_focused()
                    expect(button).to_have_attribute("aria-pressed", "true")
                    expect(groups.get_by_role("listitem")).to_have_count(3)
                    expect(books.get_by_role("listitem")).to_have_count(6)
                    page.wait_for_function("""() => {
                        const art = Array.from(document.querySelectorAll('.reader-items img'));
                        return art.length === 9 && art.every(i => i.src.startsWith('data:image/jpeg;') && i.complete && i.naturalWidth > 0);
                    }""", timeout=30000)
                    assert page.evaluate("document.documentElement.scrollWidth <= innerWidth")
                    if shots:
                        clip = region.evaluate("""el => {
                            const top = el.querySelector('h2').getBoundingClientRect().top;
                            const box = el.querySelector('[aria-labelledby="reader-groups-heading"]').getBoundingClientRect();
                            return {x: box.x + scrollX, y: top + scrollY, width: box.width, height: box.bottom - top};
                        }""")
                        page.screenshot(path=shots / f"{theme.lower()}-{mode.lower()}.png", clip=clip, full_page=True)
                    review = groups.get_by_role("button", name="Review group Moon Garden")
                    review.press("Enter")
                    changes = region.get_by_role("region", name="Review changes")
                    expect(changes.get_by_text("Opening page 2 · image text (OCR) · Moon Garden")).to_have_count(2)
                    expect(changes.get_by_role("cell").filter(has_text="Moon Garden · Ch. 2")).to_be_visible()
                    changes.get_by_role("button", name="Cancel review").press("Enter")
                    expect(review).to_be_focused()
                query = region.get_by_role("textbox", name="Search books")
                query.fill("Red Harbor")
                expect(books.get_by_role("listitem")).to_have_count(2)
                query.fill("")
                expect(books.get_by_role("listitem")).to_have_count(6)
            assert not errors, errors
        assert snapshots(reader) == before, "A reader file changed during preview."


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("exe", type=Path)
    parser.add_argument("--screenshots", type=Path)
    args = parser.parse_args()
    verify(args.exe.resolve(strict=True), args.screenshots)
    print("Passed packaged reader checks in light and dark. Six books, three groups, page-two OCR, all covers, review and cancel. Reader hashes matched.")
