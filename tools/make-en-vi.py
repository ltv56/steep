"""Builds the English-Vietnamese dictionary steep reads, from the Vietnamese Wiktionary.

    python tools/make-en-vi.py [output.jsonl]

Downloads the extract published by https://kaikki.org/viwiktionary/ (about 35 MB), keeps the
English entries, and writes %LOCALAPPDATA%\\steep\\dicts\\en-vi.jsonl. The extract mixes every
language, so it must not be copied into the dicts folder as is.
Wiktionary text is CC BY-SA 4.0 and GFDL.
"""
import gzip
import json
import os
import sys
import urllib.request
from pathlib import Path

URL = 'https://kaikki.org/viwiktionary/raw-wiktextract-data.jsonl.gz'


def english(lines):
    for line in lines:
        entry = json.loads(line)
        if entry.get('lang_code') != 'en' or not entry.get('word'):
            continue
        senses = [{'glosses': s['glosses'],
                   'examples': [{'text': x.get('text')} for x in s.get('examples', [])[:1]]}
                  for s in entry.get('senses', []) if s.get('glosses')]
        if senses:
            sounds = [s for s in entry.get('sounds', []) if s.get('ipa')]
            yield {'word': entry['word'], 'sounds': sounds[:1], 'senses': senses[:3]}


def main():
    out = Path(sys.argv[1]) if len(sys.argv) > 1 else Path(os.environ['LOCALAPPDATA'], 'steep', 'dicts', 'en-vi.jsonl')
    out.parent.mkdir(parents=True, exist_ok=True)
    # Written aside and renamed, so a broken download leaves no half dictionary.
    part = out.with_name(out.name + '.part')
    request = urllib.request.Request(URL, headers={'User-Agent': 'dictionary-builder'})
    count = 0
    with urllib.request.urlopen(request, timeout=120) as response, \
            gzip.open(response, 'rt', encoding='utf-8') as lines, open(part, 'w', encoding='utf-8') as file:
        for record in english(lines):
            file.write(json.dumps(record, ensure_ascii=False) + '\n')
            count += 1
    if not count:
        sys.exit('no English entries in the download; nothing written')
    try:
        part.replace(out)
    except PermissionError:
        sys.exit(f'{out} is in use: quit steep from the tray and run this again')
    print(f'{count} entries written to {out}')


if __name__ == '__main__':
    main()
