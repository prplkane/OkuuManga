"""Write the third-party notices shipped with the installer. Needs cargo-about and an installed pnpm workspace."""

import json
from pathlib import Path
import subprocess
from tempfile import TemporaryDirectory

ROOT = Path(__file__).resolve().parent.parent
DESKTOP = ROOT / "apps" / "desktop"
TAURI = DESKTOP / "src-tauri"
RULE = "=" * 80

with TemporaryDirectory() as scratch:
    rust_output = Path(scratch) / "rust-notices.txt"
    subprocess.run(
        ["cargo", "about", "generate", "--locked", "-c", "about.toml",
         "--output-file", rust_output, "about.hbs"],
        cwd=TAURI, check=True,
    )
    rust = rust_output.read_text(encoding="utf-8")

listed = subprocess.run("pnpm licenses list --prod --json", cwd=DESKTOP, check=True, shell=True,
                        capture_output=True, text=True, encoding="utf-8").stdout
sections = []
for license_id, packages in sorted(json.loads(listed).items()):
    for package in sorted(packages, key=lambda item: item["name"]):
        folder = Path(package["paths"][0])
        texts = [path.read_text(encoding="utf-8").replace("\r\n", "\n").strip() for path in sorted(folder.iterdir())
                 if path.name.upper().startswith("LICEN") and path.suffix != ".spdx"]
        if not texts:
            # Some packages publish only license metadata. Their license texts must then already be printed above.
            missing = [name for name in license_id.split(" OR ") if f"({name})\n" not in rust]
            if missing:
                raise SystemExit(f"{package['name']} ships no license text and none is printed for {missing}")
            texts = [f"This package is distributed under {license_id}. The license texts are printed above."]
        sections.append(f"{RULE}\n{package['name']} {package['versions'][0]} ({license_id})\n{'-' * 80}\n"
                        + "\n\n".join(texts) + "\n")

output = TAURI / "licenses" / "THIRD-PARTY-NOTICES.txt"
output.parent.mkdir(exist_ok=True)
output.write_text(rust.rstrip() + "\n\n" + "\n".join(sections), encoding="utf-8", newline="\n")
print(f"Wrote {output.relative_to(ROOT)} ({output.stat().st_size} bytes)")
