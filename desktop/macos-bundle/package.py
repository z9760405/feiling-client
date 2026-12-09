#!/usr/bin/env python3
"""Assemble FeilingClient.app, the update archive (tar.gz) and the DMG from built executables.

Everything in the bundle comes from this repository or from the executables named below:

  FEILING_MACOS_APP             universal FeilingClient executable
  FEILING_MACOS_UPDATER         universal updater executable
  FEILING_MACOS_NETWORK_HELPER  universal ndt7-client executable (see build-network-helper.sh)
  FEILING_MACOS_NETWORK_LICENSE the LICENSE file of ndt7-client-go
  FEILING_MACOS_OUTPUT_DIR      output folder; must not exist yet

The bundle is signed ad hoc. The update archive this writes is not signed by the publisher, so an
installed client will not accept it as an update until its signature is published with it.
"""
import os
from pathlib import Path
import plistlib
import re
import shutil
import subprocess

HERE = Path(__file__).resolve().parent
DESKTOP = HERE.parent
ARCHS = ('arm64', 'x86_64')


def source(name):
    path = Path(os.environ[name]).resolve()
    if not path.is_file():
        raise SystemExit(f'{name} does not name a file: {path}')
    return path


def universal(path):
    for arch in ARCHS:
        subprocess.run(['lipo', str(path), '-verify_arch', arch], check=True)


def main():
    manifest = (DESKTOP / 'Cargo.toml').read_text(encoding='utf-8')
    version = re.search(r'^\[package\].*?^version\s*=\s*"([0-9.]+)"', manifest, re.M | re.S).group(1)
    executables = {
        'FeilingClient': source('FEILING_MACOS_APP'),
        'updater': source('FEILING_MACOS_UPDATER'),
        'ndt7-client': source('FEILING_MACOS_NETWORK_HELPER'),
    }
    licence = source('FEILING_MACOS_NETWORK_LICENSE')
    out = Path(os.environ['FEILING_MACOS_OUTPUT_DIR']).resolve()
    out.mkdir(parents=True, exist_ok=False)
    stage = out / 'staging'
    app = stage / 'FeilingClient.app'
    contents = app / 'Contents'
    macos = contents / 'MacOS'
    resources = contents / 'Resources'
    macos.mkdir(parents=True)

    for name, path in executables.items():
        universal(path)
        shutil.copyfile(path, macos / name)
        (macos / name).chmod(0o755)

    # The program looks for its files next to Resources/ and under Resources/assets/.
    assets = DESKTOP / 'assets'
    shutil.copytree(assets, resources, ignore=shutil.ignore_patterns('.DS_Store'))
    (resources / 'assets').mkdir()
    for name in ('favicon.ico', 'feiling_logo.png', 'line_offical_qrcode.png'):
        shutil.copyfile(assets / name, resources / 'assets' / name)
    shutil.copyfile(HERE / 'FeilingClient.icns', resources / 'FeilingClient.icns')
    shutil.copyfile(licence, resources / 'ndt7-LICENSE.txt')

    with (HERE / 'Info.plist').open('rb') as handle:
        info = plistlib.load(handle)
    info['CFBundleShortVersionString'] = version
    info['CFBundleVersion'] = version
    with (contents / 'Info.plist').open('wb') as handle:
        plistlib.dump(info, handle)

    subprocess.run(['codesign', '--force', '--deep', '--sign', '-', str(app)], check=True)
    subprocess.run(['codesign', '--verify', '--deep', '--strict', str(app)], check=True)

    env = dict(os.environ, COPYFILE_DISABLE='1')
    archive = out / f'feiling-client-{version}-macos.tar.gz'
    subprocess.run(['tar', '-czf', str(archive), '-C', str(stage), 'FeilingClient.app'], env=env, check=True)
    (stage / 'Applications').symlink_to('/Applications')
    image = out / f'feiling-client-{version}-macos.dmg'
    subprocess.run(['hdiutil', 'create', '-volname', 'FeilingClient', '-srcfolder', str(stage),
                    '-format', 'UDZO', str(image)], check=True)
    subprocess.run(['shasum', '-a', '256', str(archive), str(image)], check=True)


if __name__ == '__main__':
    main()
