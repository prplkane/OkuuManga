"""Verify the Windows Library batch workflow and preview each exported page on an isolated profile."""

import argparse
from base64 import b64decode
from contextlib import closing
from hashlib import sha256
from io import BytesIO
import os
from pathlib import Path
import re
import shutil
import sqlite3
from zipfile import ZipFile

from PIL import Image, ImageDraw
from playwright.sync_api import expect, sync_playwright
from test_windows_installer import choose_archive, disposable_profile, launch


def source(path, title, tone, damaged=False, artwork=False, number=1):
    with ZipFile(path, "w") as cbz:
        cbz.writestr("ComicInfo.xml", f"<ComicInfo><Series>{title}</Series><Number>{number}</Number><Writer>Studio {title}</Writer></ComicInfo>")
        for name, size in ([("10", (130, 990)), ("2", (320, 150)), ("1", (128, 192))] if artwork else [("1", (100, 150))]):
            w, h = size
            img = Image.new("RGB", size, "white")
            d = ImageDraw.Draw(img)
            d.rectangle((6, 6, w//2, h-7), fill=(tone, 55, 32))
            d.rectangle((w//2, 6, w-7, h-7), fill=(190, 116, 108))
            data = BytesIO()
            img.save(data, format="PNG")
            cbz.writestr(name+".png", data.getvalue())
        if damaged:
            cbz.writestr("20.png", b"damaged page")


def configure(page, theme, profile):
    settings = page.get_by_role("tab", name="Settings")
    settings.click()
    page.get_by_role("button", name=theme, exact=True).press("Enter")
    page.get_by_role("combobox", name="Target Kobo model").select_option(profile)
    settings.press("Home")
    expect(page.get_by_role("tab", name="Library")).to_have_attribute("aria-selected", "true")


def book_path(dbfile, title):
    with closing(sqlite3.connect(dbfile.as_uri()+"?mode=ro", uri=True)) as db:
        path, = db.execute("""SELECT c.output_path FROM conversion_cache c
            JOIN packed_volumes v ON v.id=c.volume_id JOIN series s ON s.id=v.series_id
            WHERE s.title=? ORDER BY c.created_unix_secs DESC,c.rowid DESC LIMIT 1""", (title,)).fetchone()
    return Path(path)


def verify_preview(page, src, db, theme, profile):
    configure(page, theme, profile)
    row = page.locator(".queue-table tbody tr").filter(has_text="Ink Study")
    row.get_by_role("button", name="Edit", exact=True).press("Enter")
    preview = page.get_by_role("region", name="Page preview")
    if preview.get_by_role("button", name="Preview conversion").count():
        preview.get_by_role("button", name="Preview conversion").press("Enter")
    standard = theme=="Light"
    preview.get_by_label("Page contrast").select_option("standard" if standard else "neutral")
    preview.get_by_label("Double-page spreads").select_option("split" if standard else "rotate_and_split")
    preview.get_by_label("Guarded margin", exact=False).set_checked(standard)
    preview.get_by_label("Auto-slice", exact=False).set_checked(standard)
    page.get_by_label("Series reading direction").select_option("rtl" if standard else "ltr")
    while preview.get_by_role("button", name="Previous source page").is_enabled():
        preview.get_by_role("button", name="Previous source page").press("Enter")
    row.get_by_role("button", name="Convert", exact=True).press("Enter")
    expect(row).to_contain_text("Converted", timeout=60000)
    actual = []
    with ZipFile(src) as original:
        for index, name in enumerate(["1.png","2.png","10.png"]):
            source_img = preview.get_by_role("img", name="Source page "+str(index+1), exact=True)
            expect(source_img).to_be_visible(timeout=20000)
            assert b64decode(source_img.get_attribute("src").split(",")[1])==original.read(name)
            nav = preview.locator(".page-navigation").nth(1)
            count = int(re.search(r"of (\d+)",nav.inner_text()).group(1))
            if index==1: assert count >= 2
            if index==2: assert (count > 1)==standard
            for part in range(count):
                output = preview.get_by_role("img", name=f"Reader output page {part+1}", exact=True)
                expect(output).to_be_visible(timeout=15000)
                actual.append(b64decode(output.get_attribute("src").split(",")[1]))
                if part+1<count: nav.get_by_role("button",name="Next output page").press("Enter")
            if index<2: preview.get_by_role("button",name="Next source page").press("Enter")
    with ZipFile(book_path(db,"Ink Study")) as book:
        images = sorted(name for name in book.namelist() if name.startswith("OEBPS/images/page-"))
        assert [book.read(name) for name in images]==actual
    print(f"{theme} / {profile}: {len(actual)} displayed frames match the exported images byte-for-byte.", flush=True)
    preview.get_by_role("button",name="Close preview").press("Enter")


def verify_chapter_edits(page, pid, db, root):
    paths = [root/"River_c001.cbz", root/"River_c002.cbz"]
    for number, path in enumerate(paths, 1):
        source(path, "River", number*70, number=number)
        page.get_by_role("button", name=re.compile("Import CBZ")).press("Enter")
        choose_archive(pid, path)
        expect(page.get_by_role("row").filter(has_text=path.name)).to_be_visible()

    first, second = [page.get_by_role("row").filter(has_text=p.name) for p in paths]
    # The newest import may appear before the lowest chapter number.
    select_volume = first.or_(second).get_by_role("checkbox")
    for theme, series, direction in [("Light", "Stream", "ltr"), ("Dark", "Brook", "rtl")]:
        configure(page, theme, "clara-bw")
        second.get_by_role("button", name="Edit", exact=True).press("Enter")
        page.get_by_label("Series name", exact=True).fill(series)
        page.get_by_label("Series reading direction").select_option(direction)
        page.get_by_label("Chapter authors (one per line)").fill("Artist "+theme)
        if theme == "Light":
            first.get_by_role("button", name="Convert", exact=True).press("Enter")
        else:
            select_volume.press("Space")
            page.get_by_role("button", name="Convert selected volumes (1)").press("Enter")
        for row in (first, second):
            expect(row).to_contain_text("Converted", timeout=30000)
        output = book_path(db, series)
        with ZipFile(output) as book:
            opf = book.read("OEBPS/content.opf").decode()
            assert f'page-progression-direction="{direction}"' in opf
            assert series in opf and "Artist "+theme in opf
            assert len([p for p in book.namelist() if p.startswith("OEBPS/images/")]) == 2
    before = sha256(output.read_bytes()).digest()
    shutil.copyfile(paths[0], paths[1])
    first.get_by_role("button", name="Convert", exact=True).press("Enter")
    update = second.get_by_role("button", name=re.compile("^Update "))
    expect(update).to_be_visible()
    expect(select_volume).to_be_disabled()
    update.press("Enter")
    expect(page.get_by_role("alert")).to_contain_text(paths[0].name)
    expect(second.get_by_role("button", name=re.compile("as a separate book"))).to_be_visible()
    assert sha256(output.read_bytes()).digest() == before
    print("Chapter edits persisted through single and batch conversion. Duplicate replacement preserved the export.", flush=True)


def verify(binary, root, bundle_id=None):
    profile = root/"profile"
    local, roaming = profile/"AppData/Local", profile/"AppData/Roaming"
    for folder in (local,roaming): folder.mkdir(parents=True)
    env = dict(os.environ, USERPROFILE=str(profile), APPDATA=str(roaming), LOCALAPPDATA=str(local),
               WEBVIEW2_USER_DATA_FOLDER=str(root/"web"), OKUU_KOBO_MOUNTS=str(root/"empty"))
    originals = root/"incoming"
    originals.mkdir()
    existing = root/"Ink Study.cbz"
    new, bad = originals/"Second.cbz", originals/"Third.cbz"
    source(existing,"Ink Study",85,artwork=True)
    shutil.copyfile(existing, originals/"Same bytes.cbz")
    source(new,"Bridge",110)
    source(bad,"Marsh",135,damaged=True)
    with sync_playwright() as pw:
        with launch(pw,binary,env) as (page,pid):
            page.get_by_role("button",name=re.compile("Import CBZ")).click()
            choose_archive(pid,existing)
            first = page.locator(".queue-table tbody tr").filter(has_text="Ink Study")
            first.get_by_role("button",name="Convert",exact=True).press("Enter")
            expect(first).to_contain_text("Converted",timeout=60000)
            libraries = list(roaming.glob((bundle_id or "app.okuumanga.desktop*") + "/library.sqlite"))
            assert len(libraries) == 1, "Expected one Library in the disposable app profile."
            db = libraries[0]
            good=book_path(db,"Ink Study")
            stamp=good.stat().st_mtime_ns
            initial_hash=sha256(good.read_bytes()).digest()
            page.get_by_role("button",name="Import folder…").press("Enter")
            choose_archive(pid,originals)
            review=page.get_by_role("region",name="Batch import review")
            expect(review).to_contain_text("1 new · 1 existing · 1 need attention",timeout=20000)
            review.get_by_role("button",name="Import selected (1)").press("Enter")
            expect(review).to_contain_text("1 imported")
            source(bad,"Marsh",135)
            review.get_by_role("button",name="Review again").press("Enter")
            expect(review).to_contain_text("1 new · 1 existing · 0 need attention · 1 imported")
            review.get_by_role("button",name="Import selected (1)").press("Enter")
            expect(review).to_contain_text("2 imported")
            review.get_by_role("button",name="Close review").press("Enter")
            page.get_by_role("button",name="Import multiple files…").press("Enter")
            choose_archive(pid,f'"{new}" "{bad}"')
            expect(review).to_contain_text("0 new · 2 existing",timeout=20000)
            review.get_by_role("button",name="Close review").press("Enter")
            expect(page.locator(".queue-table tbody tr")).to_have_count(3)
            choose_vol=page.get_by_role("checkbox",name=re.compile("^Select volume (Bridge|Marsh)"))
            for i in range(2): choose_vol.nth(i).press("Space")
            # A source lost after import fails its conversion while the other book completes.
            moved=bad.with_suffix(".hold")
            bad.rename(moved)
            page.get_by_role("button",name="Convert selected volumes (2)").press("Enter")
            expect(page.get_by_text("1 converted · 1 failed",exact=True)).to_be_visible(timeout=60000)
            other=book_path(db,"Bridge")
            good_time=other.stat().st_mtime_ns
            moved.rename(bad)
            page.get_by_role("button",name="Retry failed volumes (1)").press("Enter")
            expect(page.get_by_text("1 converted · 0 failed",exact=True)).to_be_visible(timeout=30000)
            assert good_time==other.stat().st_mtime_ns
            assert stamp==good.stat().st_mtime_ns and sha256(good.read_bytes()).digest()==initial_hash
            print("Folder and multi-file review, damaged source repair, partial conversion and individual retry passed.",flush=True)
        with launch(pw,binary,env) as (page,pid):
            for theme, model in [("Light","clara-bw"),("Dark","libra-colour")]:
                verify_preview(page,existing,db,theme,model)
                page.get_by_role("button",name="Series grid",exact=True).press("Enter")
                search=page.get_by_role("searchbox",name="Search Library")
                search.fill("Ink Study")
                tile=page.get_by_role("button",name="Browse Ink Study")
                tile.press("Enter")
                thumb=tile.get_by_role("img",name="Ink Study cover")
                expect(thumb).to_be_visible(timeout=15000)
                assert thumb.evaluate("img => img.complete && img.naturalWidth > 0")
                volumes=page.get_by_role("region",name="Volumes in Ink Study")
                expect(volumes.get_by_role("checkbox",name=re.compile("Select volume"))).to_have_count(1)
                search.fill("No such book")
                expect(page.get_by_role("status").filter(has_text="No matching books")).to_be_visible()
                search.fill("")
                page.get_by_role("button",name="List",exact=True).press("Enter")
            expect(page.get_by_role("textbox",name="Chapter authors (one per line)")).to_have_value("Studio Ink Study")
            verify_chapter_edits(page, pid, db, root)
    print("Series covers, search, keyboard layouts and retained chapter credits passed in both themes.",flush=True)


if __name__=="__main__":
    parser=argparse.ArgumentParser(description=__doc__)
    parser.add_argument("binary",type=Path)
    args=parser.parse_args()
    with disposable_profile("oku-library-") as root:
        verify(args.binary.resolve(strict=True), root)
