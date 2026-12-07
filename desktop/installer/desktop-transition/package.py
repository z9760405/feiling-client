"""Combine one verified service payload and MSI with published legacy baselines."""
import argparse
import hashlib
import json
from pathlib import Path
import subprocess
import tempfile
import zipfile

SOURCES = (
    ('0.7.24', '{1C61DF28-F589-454F-9D74-315580B1E1C1}', 'b8bd1b370bce81f32e725751e1ff005cda958e4282971b57a2f099957cb28b9a'),
    ('0.7.25', '{B769B407-EEFC-40D8-86D9-4077FD1B0046}', '47241da91f3b2845d8da3e5f47187d99300e7e4873076a924fc6a78b73c0a0d0'),
)

def digest(data):
    return hashlib.sha256(data).hexdigest()

def main():
    p = argparse.ArgumentParser()
    p.add_argument('--core', required=True, type=Path)
    p.add_argument('--msi', required=True, type=Path)
    p.add_argument('--legacy', required=True, type=Path)
    p.add_argument('--output', required=True, type=Path)
    args = p.parse_args()
    if args.output.exists():
        raise ValueError('Refusing to overwrite a candidate/evidence')
    actions = subprocess.check_output(['msiinfo', 'export', str(args.msi), 'CustomAction'], text=True)
    if any(action in actions for action in ('LabFailAfterHealth', 'LabPauseAfterHealth')) and not args.output.name.startswith('DO-NOT-PUBLISH-'):
        raise ValueError('Fault-injected MSI requires an explicitly nonpublishable output')
    controller = Path(__file__).with_name('controller.ps1').read_bytes()
    for forbidden in (b'TransitionLab', b'Acceptance host only'):
        if forbidden in controller:
            raise ValueError('Acceptance restriction in production controller')
    with zipfile.ZipFile(args.core) as z:
        if z.testzip() is not None:
            raise ValueError('Corrupt core ZIP')
        payload = {i.filename: z.read(i) for i in z.infolist() if not i.is_dir()}
    if any(n.startswith('transition/') for n in payload):
        raise ValueError('Input must be the core payload only')
    build = json.loads(payload['service-build.json'])
    if build['version'] != '0.7.38':
        raise ValueError('Unexpected release version')
    with tempfile.TemporaryDirectory(prefix='feiling-msi-compare-') as temp:
        subprocess.run(['msiextract', '-C', temp, str(args.msi)], check=True, capture_output=True)
        extracted = Path(temp)/'FeilingClient'
        installed = {x.relative_to(extracted).as_posix(): x.read_bytes() for x in extracted.rglob('*') if x.is_file()}
        if installed != payload:
            raise ValueError('MSI and core ZIP payload mismatch')
    pins = {'schema': 2, 'version': build['version'], 'candidateHash': digest(args.msi.read_bytes()),
            'files': [{'name': n, 'hash': digest(v)} for n, v in sorted(payload.items())], 'sources': []}
    for version, product, expected in SOURCES:
        msi = args.legacy/f'published-{version}.msi'
        if digest(msi.read_bytes()) != expected:
            raise ValueError('Published legacy MSI changed')
        with tempfile.TemporaryDirectory(prefix='feiling-legacy-compare-') as temp:
            subprocess.run(['msiextract', '-C', temp, str(msi)], check=True, capture_output=True)
            extracted = Path(temp)/'FeilingClient'
            files = [{'name': x.relative_to(extracted).as_posix(), 'hash': digest(x.read_bytes())}
                     for x in sorted(extracted.rglob('*')) if x.is_file()]
        if not {'FeilingClient.exe', 'updater.exe'}.issubset({x['name'] for x in files}):
            raise ValueError('Incomplete legacy MSI')
        pins['sources'].append({'version': version, 'productCode': product, 'msiHash': expected, 'files': files})
    args.output.parent.mkdir(parents=True, exist_ok=True)
    with zipfile.ZipFile(args.output, 'x', zipfile.ZIP_DEFLATED) as z:
        for name, data in sorted(payload.items()):
            z.writestr(name, data)
        z.writestr('transition/controller.ps1', controller)
        z.write(args.msi, 'transition/candidate.msi')
        z.writestr('transition/pins.json', json.dumps(pins, indent=2))
    print(json.dumps({'version': build['version'], 'core_msi_equal': True,
                      'supported_sources': [s[0] for s in SOURCES],
                      'zip_sha256': digest(args.output.read_bytes()), 'msi_sha256': pins['candidateHash']}))

if __name__ == '__main__':
    main()
