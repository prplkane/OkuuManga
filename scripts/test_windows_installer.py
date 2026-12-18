"""Exercise the packaged Windows app with the CBZ from 'okuu hardware-fixture'."""

import argparse
from contextlib import contextmanager
from hashlib import sha256
import json
import os
from pathlib import Path
import shutil
import socket
import subprocess
import sys
import tempfile
import time
from urllib.request import urlopen
import winreg
from xml.etree import ElementTree
from zipfile import ZipFile

import pywintypes
import win32api
import win32con
import win32event
import win32gui
import win32process
import win32security
from win32com.client import Dispatch
from playwright.sync_api import expect, sync_playwright


PRODUCT = "OkuuManga"
BUNDLE_ID = "app.okuumanga.desktop"


def registry_value(hive, key, value, view=winreg.KEY_WOW64_64KEY):
    try:
        with winreg.OpenKey(hive, key, 0, winreg.KEY_READ | view) as handle:
            return winreg.QueryValueEx(handle, value)[0]
    except FileNotFoundError:
        return None


@contextmanager
def disposable_profile(prefix="okuu-reader-ui-"):
    scratch = tempfile.TemporaryDirectory(prefix=prefix)
    root = Path(scratch.name).resolve()
    assert root.parent == Path(tempfile.gettempdir()).resolve()
    try:
        yield root
    finally:
        # WebView2 may briefly finish writing its profile after the native window closes.
        for attempt in range(40):
            try:
                scratch.cleanup()
                break
            except OSError:
                if attempt == 39:
                    raise
                time.sleep(0.25)


def windows_for(pid):
    handles = []
    win32gui.EnumWindows(lambda hwnd, _: handles.append(hwnd), None)
    owned = []
    for hwnd in handles:
        try:
            owner = win32gui.GetAncestor(hwnd, win32con.GA_ROOTOWNER)
            if win32process.GetWindowThreadProcessId(owner)[1] == pid:
                owned.append(hwnd)
        except pywintypes.error as error:
            # A native window may close between enumeration and the owner lookup.
            if error.winerror != 1400:
                raise
    return owned


def choose_archive(pid, source):
    deadline = time.monotonic() + 30
    dialog_seen = False
    while time.monotonic() < deadline:
        for dialog in windows_for(pid):
            try:
                if win32gui.GetClassName(dialog) != "#32770":
                    continue
                dialog_seen = True
                fields = []
                win32gui.EnumChildWindows(dialog, lambda hwnd, _: fields.append(hwnd), None)
                names = [hwnd for hwnd in fields if win32gui.GetClassName(hwnd) == "Edit"
                         and win32gui.IsWindowVisible(hwnd)
                         and (win32gui.GetDlgCtrlID(hwnd) == 1152
                              or "ComboBox" in win32gui.GetClassName(win32gui.GetParent(hwnd)))]
                if names:
                    filename = max(names, key=lambda h: win32gui.GetWindowRect(h)[1])
                    win32gui.SendMessage(filename, win32con.WM_SETTEXT, 0, str(source))
                    win32gui.PostMessage(win32gui.GetDlgItem(dialog, win32con.IDOK), win32con.BM_CLICK, 0, 0)
                    return
            except pywintypes.error as error:
                # The picker or one of its children can close after windows_for returned.
                if error.winerror != 1400:
                    raise
        time.sleep(0.1)
    if dialog_seen:
        raise RuntimeError("The file picker opened but its filename field was unavailable.")
    raise RuntimeError("The installed app did not open its file picker.")


def start_as_user(exe, env):
    # WebView2 ignores WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS in an app that runs as administrator, which is how a
    # hosted runner starts every process. Start the app with a standard user's token instead.
    token = win32security.OpenProcessToken(win32api.GetCurrentProcess(), win32con.MAXIMUM_ALLOWED)
    limited = win32security.CreateRestrictedToken(token, 0x4, None, None, None)  # LUA_TOKEN
    medium = win32security.ConvertStringSidToSid("S-1-16-8192")
    win32security.SetTokenInformation(limited, win32security.TokenIntegrityLevel, (medium, 0x20))  # SE_GROUP_INTEGRITY
    startup = win32process.STARTUPINFO()
    startup.dwFlags = win32con.STARTF_USESHOWWINDOW
    startup.wShowWindow = win32con.SW_HIDE
    process, _, pid, _ = win32process.CreateProcessAsUser(
        limited, str(exe), None, None, None, False, win32con.CREATE_UNICODE_ENVIRONMENT, env, str(exe.parent), startup)
    return process, pid


def exited(process, wait_ms=0):
    return win32event.WaitForSingleObject(process, wait_ms) == win32event.WAIT_OBJECT_0


@contextmanager
def launch(playwright, exe, env):
    with socket.socket() as probe:
        probe.bind(("127.0.0.1", 0))
        port = probe.getsockname()[1]
    endpoint = f"http://127.0.0.1:{port}"
    env = dict(env, WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS=
               f"--remote-debugging-address=127.0.0.1 --remote-debugging-port={port}")
    process, pid = start_as_user(exe, env)
    try:
        deadline = time.monotonic() + 60
        while time.monotonic() < deadline:
            if exited(process):
                raise RuntimeError(f"The installed app exited on startup ({win32process.GetExitCodeProcess(process)}).")
            try:
                with urlopen(endpoint + "/json/version", timeout=1):
                    break
            except OSError:
                time.sleep(0.2)
        else:
            raise RuntimeError("Timed out waiting for the installed WebView2 window.")
        browser = playwright.chromium.connect_over_cdp(endpoint)
        context = browser.contexts[0]
        page = context.pages[0] if context.pages else context.wait_for_event("page")
        context.new_cdp_session(page).send("Emulation.setFocusEmulationEnabled", {"enabled": True})
        page.bring_to_front()
        expect(page.get_by_role("heading", name="Library", exact=True)).to_be_visible(timeout=30000)
        expect(page.get_by_role("button", name="Import CBZ / ZIP / 7z…")).to_be_enabled(timeout=30000)
        library_tab = page.get_by_role("tab", name="Library")
        # Give the hidden native WebView input focus before sending keyboard events over CDP.
        library_tab.click()
        expect(library_tab).to_be_focused()
        yield page, pid
    finally:
        for hwnd in windows_for(pid):
            if win32gui.GetWindowText(hwnd) == PRODUCT:
                win32gui.PostMessage(hwnd, win32con.WM_CLOSE, 0, 0)
        if not exited(process, 15000):
            win32process.TerminateProcess(process, 1)
            exited(process, 15000)
            raise RuntimeError("The installed app did not close normally.")


def check_workflow(exe, env, source, bundle_id=BUNDLE_ID):
    local = Path(env["LOCALAPPDATA"]) / bundle_id
    library = Path(env["APPDATA"]) / bundle_id / "library.sqlite"
    with sync_playwright() as playwright:
        with launch(playwright, exe, env) as (page, pid):
            expect(page.get_by_role("tab")).to_have_text(["Library", "Discover", "My Reader", "Settings"])
            expect(page.get_by_text("Import a manga archive to start your library.")).to_be_visible()
            page.get_by_role("button", name="Import CBZ / ZIP / 7z…").click()
            choose_archive(pid, source)
            page.get_by_role("button", name="Convert", exact=True).press("Enter")
            expect(page.get_by_text("Converted — ready for Kobo")).to_be_visible(timeout=60000)
        with launch(playwright, exe, env) as (page, _):
            row = page.get_by_role("row").filter(has=page.get_by_role("button", name="Convert", exact=True))
            expect(row).to_have_count(1)
            expect(row).to_contain_text("Installer Sample")
    book, = local.rglob("*.kepub.epub")
    with ZipFile(book) as epub:
        assert epub.testzip() is None
        container = ElementTree.fromstring(epub.read("META-INF/container.xml"))
        package = container.find(".//{*}rootfile").attrib["full-path"]
        spine = ElementTree.fromstring(epub.read(package)).find("{*}spine")
        assert spine.get("page-progression-direction") == "rtl" and len(spine.findall("{*}itemref")) == 6
    assert library.is_file()
    return library, book


def check_installer(installer, fixture, root, check_shortcuts, simulated_kobo=False, expected_version=None,
                    side_by_side=False):
    product = "OkuuManga Beta" if side_by_side else PRODUCT
    bundle_id = BUNDLE_ID + ".beta" if side_by_side else BUNDLE_ID
    uninstall_key = rf"Software\Microsoft\Windows\CurrentVersion\Uninstall\{product}"
    install_key = rf"Software\OkuuManga Contributors\{product}"
    language, codepage = win32api.GetFileVersionInfo(str(installer), r"\VarFileInfo\Translation")[0]
    label = win32api.GetFileVersionInfo(str(installer), rf"\StringFileInfo\{language:04x}{codepage:04x}\ProductName")
    if label != product:
        raise ValueError(f"Installer is for {label!r}; the requested test profile is for {product!r}.")
    profile = root / "profile"
    local = profile / "AppData" / "Local"
    roaming = profile / "AppData" / "Roaming"
    for folder in (local, roaming):
        folder.mkdir(parents=True)
    env = dict(os.environ, USERPROFILE=str(profile), LOCALAPPDATA=str(local), APPDATA=str(roaming),
               WEBVIEW2_USER_DATA_FOLDER=str(root / "webview"), OKUU_KOBO_MOUNTS=str(root / "empty-reader"))
    if simulated_kobo:
        from test_reader_management import verify as verify_management, verify_installed_transfer
        from test_reader_shelves import verify as verify_shelves, verify_names_and_groups
        from test_discover_beta import verify as verify_discover
        from test_saved_catalogs import verify_fixture as verify_saved_catalogs
        from test_reader_views import fixture as make_reader, verify as verify_views
        reader = root / "reader"
        make_reader(reader)
        env["OKUU_KOBO_MOUNTS"] = str(reader)
    # Verify Windows' own Known Folder API in a fresh process before launching the installer.
    shell_folders = subprocess.check_output([sys.executable, "-c", """
import ctypes, json, os, sys
from pathlib import Path
def known_folder(folder):
    path = ctypes.create_unicode_buffer(260)
    assert ctypes.windll.shell32.SHGetFolderPathW(None, folder, None, 0, path) == 0
    return path.value
for key, folder in [('APPDATA', 26), ('LOCALAPPDATA', 28)]:
    assert Path(known_folder(folder)) == Path(os.environ[key]), f'{key} is outside the disposable profile'
print(json.dumps([known_folder(2 | 0x4000), known_folder(16 | 0x4000)] if sys.argv[1] == 'shortcuts' else []))
""", "shortcuts" if check_shortcuts else "isolated"], env=env, text=True)
    shortcuts = [Path(directory) / (product + ".lnk") for directory in json.loads(shell_folders)]
    if check_shortcuts and any(link.exists() for link in shortcuts):
        raise RuntimeError("A product shortcut already exists. Use the default isolated test here.")
    for link in shortcuts:
        if link.parent.is_relative_to(profile):
            link.parent.mkdir(parents=True, exist_ok=True)
    for hive in (winreg.HKEY_CURRENT_USER, winreg.HKEY_LOCAL_MACHINE):
        for view in (winreg.KEY_WOW64_32KEY, winreg.KEY_WOW64_64KEY):
            if (registry_value(hive, uninstall_key, "DisplayName", view)
                    or registry_value(hive, install_key, "", view)):
                raise RuntimeError("Use a Windows account without an existing OkuuManga installation.")
    source = root / "Installer Sample v01 ch001.cbz"
    shutil.copyfile(fixture, source)
    checksum = sha256(source.read_bytes()).digest()
    folder = local / product
    exe, uninstall = folder / "okuu-desktop.exe", folder / "uninstall.exe"
    try:
        flags = ["/S"] if check_shortcuts else ["/S", "/NS"]
        subprocess.run([str(installer), *flags], env=env, check=True, timeout=300)
        installed_at = registry_value(winreg.HKEY_CURRENT_USER, uninstall_key, "InstallLocation")
        assert installed_at and Path(installed_at.strip('"')) == folder and exe.is_file()
        version = registry_value(winreg.HKEY_CURRENT_USER, uninstall_key, "DisplayVersion")
        assert version and (expected_version is None or version == expected_version), version
        print(f"Installed version {version}, executable SHA-256 {sha256(exe.read_bytes()).hexdigest()}.", flush=True)
        if check_shortcuts:
            shell = Dispatch("WScript.Shell")
            for link in shortcuts:
                assert link.is_file() and Path(shell.CreateShortcut(str(link)).TargetPath) == exe
        for notice in ("OkuuManga-MIT.txt", "IBM-Plex-OFL.txt", "THIRD-PARTY-NOTICES.txt"):
            assert (folder / "licenses" / notice).is_file(), notice
        library, book = check_workflow(exe, env, source, bundle_id)
        print("Installed per user, opened all four tab labels, imported with the native picker, "
              "converted six right-to-left pages and found the book after restart.", flush=True)
        if simulated_kobo:
            verify_installed_transfer(exe, env, reader, book)
            verify_views(exe, None)
            print("The installed app showed three series with covers and opening-page evidence in both themes.", flush=True)
            verify_management(exe, None)
            verify_shelves(exe)
            verify_names_and_groups(exe)
            verify_discover(exe)
            verify_saved_catalogs(exe)
            from test_library_beta import verify as verify_library
            verify_library(exe, root / "batch-preview", bundle_id)
        saved = {path: sha256(path.read_bytes()).digest() for path in (library, book)}
    finally:
        if uninstall.is_file():
            subprocess.run([str(uninstall), "/S"], env=env, check=True, timeout=120)
            deadline = time.monotonic() + 45
            while time.monotonic() < deadline and (exe.exists() or uninstall.exists()
                    or registry_value(winreg.HKEY_CURRENT_USER, uninstall_key, "DisplayName")):
                time.sleep(0.2)
            assert not exe.exists() and not uninstall.exists()
            assert registry_value(winreg.HKEY_CURRENT_USER, uninstall_key, "DisplayName") is None
            if check_shortcuts:
                assert all(not link.exists() for link in shortcuts)
            # NSIS remembers the last install location for reinstalls.
            if registry_value(winreg.HKEY_CURRENT_USER, install_key, "") == str(folder):
                with winreg.OpenKey(winreg.HKEY_CURRENT_USER, install_key, 0,
                                    winreg.KEY_SET_VALUE | winreg.KEY_WOW64_64KEY) as key:
                    winreg.DeleteValue(key, "")
    assert all(sha256(path.read_bytes()).digest() == digest for path, digest in saved.items())
    assert sha256(source.read_bytes()).digest() == checksum
    if check_shortcuts:
        print("Start menu and Desktop shortcuts pointed to the installed app and were removed on uninstall.")
    print("Uninstall removed the program and registration and preserved the library, book and source.")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("installer", type=Path)
    parser.add_argument("fixture", type=Path)
    parser.add_argument("--shortcuts", action="store_true", help="Check shortcut creation on a clean account.")
    parser.add_argument("--side-by-side", action="store_true", help="Test the independently installed OkuuManga Beta package.")
    parser.add_argument("--simulated-kobo", action="store_true", help="Exercise transfers and My Reader on simulated Kobos.")
    parser.add_argument("--expect-version", help="Verify the version Windows registers for this installer.")
    args = parser.parse_args()
    with disposable_profile("okuu-install-") as root:
        check_installer(args.installer.resolve(strict=True), args.fixture.resolve(strict=True), root,
                        args.shortcuts, args.simulated_kobo, args.expect_version, args.side_by_side)
