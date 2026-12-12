#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-3.0-only
"""Install the EmblemWeave icon and desktop entry for the current user.

A native Linux launcher that is started from a folder has no desktop identity:
KDE and GNOME then draw a generic icon in the taskbar and the window switcher,
because the running window's app id matches no `.desktop` file. This tool puts
the pieces where the desktop looks for them:

  <prefix>/share/icons/hicolor/<size>x<size>/apps/emblemweave.png
  <prefix>/share/applications/emblemweave.desktop

The desktop entry keeps `StartupWMClass=EmblemWeave`, which is the app id the
launcher's window carries, so the running window and the menu entry are the same
application: one icon in the menu, the taskbar, the switcher and a pin.

  python tools/install_linux_desktop.py
  python tools/install_linux_desktop.py --exec ~/EmblemWeave/EmblemWeave
  python tools/install_linux_desktop.py --prefix /usr/local   # needs root

Nothing here needs Wine, Proton or a Windows executable.
"""

from __future__ import annotations

import argparse
import os
import shutil
import subprocess
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
ICONS = ROOT / "packaging" / "linux" / "icons"
DESKTOP = ROOT / "packaging" / "linux" / "emblemweave.desktop"
ICON_NAME = "emblemweave"


def find_launcher(explicit: str | None) -> str:
    """The launcher command the desktop entry runs."""
    if explicit:
        path = Path(explicit).expanduser()
        if not path.is_file():
            raise SystemExit(f"{path} is not a file")
        return str(path.resolve())
    on_path = shutil.which("EmblemWeave")
    if on_path:
        return on_path
    for guess in (
        ROOT / "target" / "release" / "EmblemWeave",
        ROOT / "target" / "x86_64-unknown-linux-gnu" / "release" / "EmblemWeave",
    ):
        if guess.is_file():
            return str(guess)
    raise SystemExit(
        "no EmblemWeave launcher found: pass --exec /path/to/EmblemWeave, or put it on PATH"
    )


def refresh_caches(prefix: Path) -> None:
    """Tell the desktop the new files exist, where the tool is installed."""
    apps = prefix / "share" / "applications"
    icons = prefix / "share" / "icons" / "hicolor"
    for cmd in (
        ["update-desktop-database", str(apps)],
        ["gtk-update-icon-cache", "-f", "-t", str(icons)],
        ["kbuildsycoca6", "--noincremental"],
        ["kbuildsycoca5", "--noincremental"],
    ):
        if shutil.which(cmd[0]):
            subprocess.run(cmd, check=False, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)


def main() -> None:
    ap = argparse.ArgumentParser()
    ap.add_argument("--prefix", default="~/.local", help="install prefix (default: ~/.local)")
    ap.add_argument("--exec", dest="exec_path", default=None, help="path to the EmblemWeave launcher")
    args = ap.parse_args()

    prefix = Path(args.prefix).expanduser().resolve()
    launcher = find_launcher(args.exec_path)

    if not ICONS.is_dir():
        raise SystemExit(f"{ICONS.relative_to(ROOT)} is missing: run tools/make_linux_icons.py first")

    installed = 0
    for png in sorted(ICONS.glob("hicolor/*/apps/*.png")):
        rel = png.relative_to(ICONS)
        target = prefix / "share" / "icons" / rel
        target.parent.mkdir(parents=True, exist_ok=True)
        shutil.copyfile(png, target)
        installed += 1

    text = DESKTOP.read_text(encoding="utf-8")
    # The entry runs the launcher by absolute path: a folder install is not on
    # PATH, and a desktop session does not inherit the shell's PATH anyway.
    text = text.replace("Exec=EmblemWeave %U", f"Exec={launcher} %U")
    text = text.replace("TryExec=EmblemWeave", f"TryExec={launcher}")
    entry = prefix / "share" / "applications" / f"{ICON_NAME}.desktop"
    entry.parent.mkdir(parents=True, exist_ok=True)
    entry.write_text(text, encoding="utf-8")
    entry.chmod(0o644)

    refresh_caches(prefix)
    print(f"installed {installed} icons under {prefix / 'share' / 'icons' / 'hicolor'}")
    print(f"installed {entry}")
    print(f"the entry runs {launcher}")
    if os.environ.get("XDG_CURRENT_DESKTOP", "").lower().startswith("kde"):
        print("KDE: the launcher's taskbar icon updates the next time it starts")


if __name__ == "__main__":
    sys.exit(main())
