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
"""
import argparse
import hashlib
import os
import shutil
import subprocess
import sys
import tempfile
import tomllib
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
APP_ID = 'io.github.ubruckhaus.CosmicMaprismaWlanMonitor'
BIN = 'maprisma-wlan-monitor'
NAME = 'Maprisma WLAN Monitor'
FILE = 'Maprisma-WLAN-Monitor'
BINARIES = (BIN, f'{BIN}-tray')
# script name -> executable?
SCRIPTS = {'wlan-monitor.py': False, 'net_monitor.py': False, 'wifi_setup.py': False, 'wlan-mcp.py': True}
ICONS = {f'{APP_ID}{s}-symbolic.svg': f'{APP_ID}{s}-symbolic.svg' for s in ('', '-active', '-off')}
STEM = f'{APP_ID}-symbolic'
TOOL = Path.home() / 'Applications/appimagetool-1.9.1-x86_64.AppImage'
TOOL_SHA = 'ed4ce84f0d9caff66f50bcca6ff6f35aae54ce8135408b3fa33abfc3cb384eb0'
RUNTIME = Path.home() / 'Applications/appimage-runtime-20251108-x86_64'
RUNTIME_SHA = '2fca8b443c92510f1483a883f60061ad09b46b978b2631c807cd873a47ec260d'
APPRUN = f'''#!/bin/sh
here="$(dirname "$(readlink -f "$0")")"
export PATH="$here/usr/bin:$PATH"
export XDG_DATA_DIRS="$here/usr/share:${{XDG_DATA_DIRS:-/usr/local/share:/usr/share}}"
if [ "$#" -eq 0 ]; then
    exec "$here/usr/bin/{BIN}" --window
fi
exec "$here/usr/bin/{BIN}" "$@"
'''


def checked(path: Path, sha: str) -> Path:
    if not path.is_file():
        sys.exit(f'{path} is missing')
    if hashlib.sha256(path.read_bytes()).hexdigest() != sha:
        sys.exit(f'{path} is not the pinned file (SHA-256 differs)')
    return path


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
    parser.add_argument('--tool', type=Path, default=TOOL)
    parser.add_argument('--runtime', type=Path, default=RUNTIME)
    args = parser.parse_args()
    ver = tomllib.loads((ROOT / 'Cargo.toml').read_text())['package']['version']
    tool = checked(args.tool, TOOL_SHA) if args.tool == TOOL else args.tool
    runtime = checked(args.runtime, RUNTIME_SHA) if args.runtime == RUNTIME else args.runtime
    subprocess.run(['cargo', 'build', '--release', '--locked'], cwd=ROOT, check=True)
    built = Path(os.environ.get('CARGO_TARGET_DIR') or ROOT / 'target')
    if not built.is_absolute():
        built = ROOT / built
    built = built / 'release'
    dist = ROOT / 'dist'
    dist.mkdir(exist_ok=True)
    out = dist / f'{FILE}-{ver}-x86_64.AppImage'
    with tempfile.TemporaryDirectory(prefix='appimage-', dir=dist) as temp:
        appdir = Path(temp) / f'{FILE.replace("-", "")}.AppDir'
        for name in BINARIES:
            target = appdir / 'usr/bin' / name
            target.parent.mkdir(parents=True, exist_ok=True)
            shutil.copy2(built / name, target)
            target.chmod(0o755)
        scripts = appdir / f'usr/share/{BIN}/scripts'
        scripts.mkdir(parents=True)
        for name, executable in SCRIPTS.items():
            shutil.copy2(ROOT / 'scripts' / name, scripts / name)
            (scripts / name).chmod(0o755 if executable else 0o644)
        icons = appdir / 'usr/share/icons/hicolor/scalable/apps'
        icons.mkdir(parents=True)
        for source, name in ICONS.items():
            shutil.copy2(ROOT / 'data/icons' / source, icons / name)
        shutil.copy2(ROOT / 'LICENSE', appdir / 'usr/share/LICENSE')
        (appdir / f'{APP_ID}.desktop').write_text(desktop_entry(), encoding='utf-8')
        shutil.copy2(icons / f'{STEM}.svg', appdir / f'{STEM}.svg')
        (appdir / '.DirIcon').symlink_to(f'{STEM}.svg')
        (appdir / 'AppRun').write_text(APPRUN)
        (appdir / 'AppRun').chmod(0o755)
        out.unlink(missing_ok=True)
        env = {**os.environ, 'ARCH': 'x86_64', 'APPIMAGE_EXTRACT_AND_RUN': '1'}
        subprocess.run([str(tool), '--runtime-file', str(runtime), str(appdir), str(out)],
                       env=env, check=True)
    digest = hashlib.sha256(out.read_bytes()).hexdigest()
    (dist / f'{out.name}.sha256').write_text(f'{digest}  {out.name}\n')
    print(f'\n{out}\nsha256 {digest}')


if __name__ == '__main__':
    main()
