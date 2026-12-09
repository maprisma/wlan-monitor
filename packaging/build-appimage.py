#!/usr/bin/env python3
"""The Maprisma WLAN Monitor AppImage: dist/Maprisma-WLAN-Monitor-<version>-x86_64.AppImage and its SHA-256.

Builds the release binaries (cargo build --release --locked) and lays out an AppDir the way install.sh
lays out ~/.local, so the binary finds its helpers at exe/../share/maprisma-wlan-monitor/scripts:

    usr/bin/maprisma-wlan-monitor, usr/bin/maprisma-wlan-monitor-tray
    usr/share/maprisma-wlan-monitor/scripts/…            the helper scripts
    usr/share/icons/hicolor/scalable/apps/…  the icons
    usr/share/LICENSE

and at the top a plain desktop entry (a window app, not the COSMIC applet), the icon, .DirIcon and an AppRun
that starts `maprisma-wlan-monitor --window` (arguments, if any, are passed through instead). appimagetool and its runtime
are pinned, checked files (no download while building):

    packaging/build-appimage.py [--tool <appimagetool>] [--runtime <runtime-x86_64>]

defaults ~/Applications/appimagetool-1.9.1-x86_64.AppImage and
~/Applications/appimage-runtime-20251108-x86_64 (AppImage/type2-runtime release 20251108).
CARGO_TARGET_DIR is honoured. Never touches ~/.local (does not run install.sh).

The AppDir top (desktop entry, icon, .DirIcon, AppRun), appimagetool and the checksum are done by
packaging/appimage.py, a byte-identical copy of maprisma-kit-rs tools/appimage.py (never edit it here:
the kit's tools/check-appimage.py compares the copies, `--write` refreshes them); this script builds
the binaries and lays out usr/.
"""
import argparse
import os
import shutil
import subprocess
import sys
import tempfile
import tomllib
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
sys.path.insert(0, str(Path(__file__).resolve().parent))
sys.dont_write_bytecode = True  # no packaging/__pycache__ from the import below
import appimage  # noqa: E402  (packaging/appimage.py)

APP_ID = 'io.github.ubruckhaus.CosmicMaprismaWlanMonitor'
BIN = 'maprisma-wlan-monitor'
NAME = 'Maprisma WLAN Monitor'
FILE = 'Maprisma-WLAN-Monitor'
BINARIES = (BIN, f'{BIN}-tray')
# script name -> executable?
SCRIPTS = {'wlan-monitor.py': False, 'net_monitor.py': False, 'wifi_setup.py': False, 'wlan-mcp.py': True}
ICONS = {f'{APP_ID}{s}-symbolic.svg': f'{APP_ID}{s}-symbolic.svg' for s in ('', '-active', '-off')}
STEM = f'{APP_ID}-symbolic'


def desktop_entry() -> str:
    """Name/Comment (with translations) from the applet entry; the rest for a normal window app."""
    source = (ROOT / f'data/{APP_ID}.desktop').read_text(encoding='utf-8').splitlines()
    names = [line for line in source if line.startswith(('Name=', 'Name['))]
    comments = [line for line in source if line.startswith(('Comment=', 'Comment['))]
    return '\n'.join(['[Desktop Entry]', 'Type=Application', *names, *comments,
                      f'Exec={BIN} --window', f'Icon={STEM}', 'Terminal=false',
                      'Categories=System;Monitor;Utility;', '']) + '\n'


def main():
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument('--tool', type=Path, help='appimagetool (default: the pinned, checked one)')
    parser.add_argument('--runtime', type=Path, help='type2 runtime (default: the pinned, checked one)')
    args = parser.parse_args()
    ver = tomllib.loads((ROOT / 'Cargo.toml').read_text())['package']['version']
    try:
        tool, runtime = appimage.tools(args.tool, args.runtime)
    except appimage.AppImageError as error:
        sys.exit(f'Error: {error}')
    subprocess.run(['cargo', 'build', '--release', '--locked'], cwd=ROOT, check=True)
    built = Path(os.environ.get('CARGO_TARGET_DIR') or ROOT / 'target')
    if not built.is_absolute():
        built = ROOT / built
    built = built / 'release'
    dist = ROOT / 'dist'
    dist.mkdir(exist_ok=True)
    out = dist / f'{FILE}-{ver}-x86_64.AppImage'
    with tempfile.TemporaryDirectory(prefix='appimage-usr-', dir=dist) as temp:
        usr = Path(temp) / 'usr'
        for name in BINARIES:
            target = usr / 'bin' / name
            target.parent.mkdir(parents=True, exist_ok=True)
            shutil.copy2(built / name, target)
            target.chmod(0o755)
        scripts = usr / f'share/{BIN}/scripts'
        scripts.mkdir(parents=True)
        for name, executable in SCRIPTS.items():
            shutil.copy2(ROOT / 'scripts' / name, scripts / name)
            (scripts / name).chmod(0o755 if executable else 0o644)
        icons = usr / 'share/icons/hicolor/scalable/apps'
        icons.mkdir(parents=True)
        for source, name in ICONS.items():
            shutil.copy2(ROOT / 'data/icons' / source, icons / name)
        desktop = Path(temp) / f'{APP_ID}.desktop'
        desktop.write_text(desktop_entry(), encoding='utf-8')
        try:
            digest = appimage.build(out=out, desktop=desktop, icon=icons / f'{STEM}.svg',
                                    apprun=appimage.apprun(f'usr/bin/{BIN}', ['--window'], env_paths=True),
                                    usr=usr, license_file=ROOT / 'LICENSE', tool=tool, runtime=runtime)
        except appimage.AppImageError as error:
            sys.exit(f'Error: {error}')
    print(f'\n{out}\nsha256 {digest}')


if __name__ == '__main__':
    main()
