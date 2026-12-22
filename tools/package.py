"""Builds the two release zips into dist/.

    cargo build --release
    python tools/package.py

steep-<version>-windows-x64.zip holds the program. The -with-dictionaries zip also holds a
`dicts` folder, which steep reads from beside its exe. Dictionaries are downloaded once
into target/dicts.
"""
import json
import shutil
import subprocess
import sys
import urllib.request
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
CVDICT = 'https://raw.githubusercontent.com/ph0ngp/CVDICT/master/CVDICT.u8'
NOTICE = """The files in this folder are not covered by steep's MIT licence.

cedict_ts.u8
  CVDICT by Phong Phan, https://github.com/ph0ngp/CVDICT, translated from CC-CEDICT
  (https://www.mdbg.net/chinese/dictionary?page=cc-cedict). Not modified.
  Licence: CC BY-SA 4.0, https://creativecommons.org/licenses/by-sa/4.0/

en-vi.jsonl
  Vietnamese Wiktionary (https://vi.wiktionary.org), extracted by https://kaikki.org/viwiktionary/.
  Modified: only English entries, and only their glosses, one example each and IPA.
  Licence: CC BY-SA 4.0, https://creativecommons.org/licenses/by-sa/4.0/, and GFDL,
  https://www.gnu.org/licenses/fdl-1.3.html
"""


def cargo_metadata():
    out = subprocess.run(['cargo', 'metadata', '--format-version', '1', '--filter-platform', 'x86_64-pc-windows-msvc'],
                         cwd=ROOT, check=True, capture_output=True).stdout
    return json.loads(out)


def third_party(meta):
    built = {node['id'] for node in meta['resolve']['nodes']}
    text = ['Third-party crates built into steep.exe, with their licences. SQLite itself is in the public domain.']
    for crate in sorted(meta['packages'], key=lambda c: c['name']):
        if crate['id'] not in built or crate['name'] == 'steep':
            continue
        text.append(f"\n{'=' * 70}\n{crate['name']} {crate['version']}  ({crate['license']})\n{crate.get('repository') or ''}")
        folder = Path(crate['manifest_path']).parent
        found = sorted(f for f in folder.iterdir()
                       if f.is_file() and f.name.upper().startswith(('LICENSE', 'LICENCE', 'COPYING', 'NOTICE', 'UNLICENSE')))
        if not found:
            sys.exit(f"no licence file in {crate['name']}")
        text += [f"\n--- {f.name} ---\n{f.read_text(encoding='utf-8', errors='replace')}" for f in found]
    return '\n'.join(text)


def dictionaries(cache):
    cache.mkdir(parents=True, exist_ok=True)
    chinese, english = cache / 'cedict_ts.u8', cache / 'en-vi.jsonl'
    if not chinese.exists():
        part = cache / 'cedict.part'
        urllib.request.urlretrieve(CVDICT, part)
        part.replace(chinese)
    if not english.exists():
        subprocess.run([sys.executable, ROOT / 'tools' / 'make-en-vi.py', english], check=True)
    return chinese, english


def main():
    meta = cargo_metadata()
    version = next(p['version'] for p in meta['packages'] if p['name'] == 'steep')
    exe = ROOT / 'target' / 'release' / 'steep.exe'
    built = subprocess.run([exe, '--version'], check=True, capture_output=True, text=True).stdout.strip()
    if built != f'steep {version}':
        sys.exit(f'{exe} is "{built}", not {version}: run cargo build --release')
    dist, stage = ROOT / 'dist', ROOT / 'target' / 'package'
    dist.mkdir(exist_ok=True)
    licences = third_party(meta)
    for suffix in ('', '-with-dictionaries'):
        folder = stage / f'steep-{version}-windows-x64{suffix}'
        shutil.rmtree(folder, ignore_errors=True)
        folder.mkdir(parents=True)
        for file in (exe, ROOT / 'README.md', ROOT / 'LICENSE'):
            shutil.copy(file, folder)
        (folder / 'THIRD-PARTY-LICENSES.txt').write_text(licences, encoding='utf-8')
        if suffix:
            (folder / 'dicts').mkdir()
            for file in dictionaries(ROOT / 'target' / 'dicts'):
                shutil.copy(file, folder / 'dicts')
            (folder / 'dicts' / 'DICTIONARIES.txt').write_text(NOTICE, encoding='utf-8')
        archive = shutil.make_archive(str(dist / folder.name), 'zip', folder)
        print(f'{Path(archive).stat().st_size / 1e6:.1f} MB  {archive}')


if __name__ == '__main__':
    main()
