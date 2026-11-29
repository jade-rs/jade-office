#!/usr/bin/env python3
"""Build the public Word evidence index from jade-office's pinned jade-core."""

import argparse
from hashlib import sha256
from io import BytesIO
import json
from pathlib import Path, PurePosixPath
import re
import subprocess
import xml.etree.ElementTree as ET
from zipfile import BadZipFile, ZipFile


ORACLE = 'tests/word-oracle'
MAC = f'{ORACLE}/mac-elsa-synthetic'
WINDOWS = f'{ORACLE}/windows'
ROOT = Path(__file__).resolve().parents[1]
WORD_NS = '{http://schemas.openxmlformats.org/wordprocessingml/2006/main}'
STRICT_WORD_NS = '{http://purl.oclc.org/ooxml/wordprocessingml/main}'
COMPAT_URI = 'http://schemas.microsoft.com/office/word'


class GitTree:
    def __init__(self, repo, revision):
        self.command = ['git', '-C', str(repo)]
        self.revision = revision

    def __enter__(self):
        self.reader = subprocess.Popen(
            [*self.command, 'cat-file', '--batch'], stdin=subprocess.PIPE, stdout=subprocess.PIPE
        )
        return self

    def __exit__(self, *_):
        self.reader.stdin.close()
        self.reader.stdout.close()
        self.reader.wait()

    def files(self, prefix):
        return subprocess.check_output(
            [*self.command, 'ls-tree', '-rz', '--name-only', self.revision, '--', prefix]
        ).decode('utf-8').split('\0')[:-1]

    def read(self, path):
        self.reader.stdin.write(f'{self.revision}:{path}\n'.encode())
        self.reader.stdin.flush()
        header = self.reader.stdout.readline().strip().split()
        if header and header[-1] == b'missing':
            return None
        if len(header) != 3 or header[1] != b'blob':
            raise ValueError(f'Cannot read {path} at {self.revision}')
        content = self.reader.stdout.read(int(header[2]))
        if self.reader.stdout.read(1) != b'\n':
            raise ValueError(f'Incomplete Git object for {path}')
        return content

    def json(self, path):
        content = self.read(path)
        if content is None:
            raise ValueError(f'Missing evidence index: {path}')
        return json.loads(content)


def compatibility_mode(docx):
    try:
        with ZipFile(BytesIO(docx)) as package:
            if 'word/settings.xml' not in package.namelist():
                return 'unset'
            settings = ET.fromstring(package.read('word/settings.xml'))
    except (BadZipFile, ET.ParseError, RuntimeError):
        return 'unknown'

    for ns in (WORD_NS, STRICT_WORD_NS):
        for setting in settings.findall(f'{ns}compat/{ns}compatSetting'):
            if (setting.get(f'{ns}name'), setting.get(f'{ns}uri')) == ('compatibilityMode', COMPAT_URI):
                value = setting.get(f'{ns}val', '')
                return value if value.isdecimal() else 'unknown'
    return 'unset'


def build(tree):
    registry = tree.json(f'{ORACLE}/platform-coordinates.json')['fixtures']
    shared_hashes = {case['source']['sha256'] for case in registry}
    mac_shared = {case['mac_manifest']['file'] for case in registry}
    modes = {}
    records = {}

    def inspect(digest, paths):
        current = modes.get(digest, 'unknown')
        if current != 'unknown':
            return
        for path in dict.fromkeys(paths):
            content = tree.read(path)
            if content is not None and sha256(content).hexdigest() == digest:
                modes[digest] = compatibility_mode(content)
                return

    def record(platform, version, build_id, digest, name, kind, evidence):
        key = (platform, version or '', build_id or '', digest)
        if key in records and (kind != 'shared' or records[key]['kind'] == 'shared'):
            return
        records[key] = {
            'platform': platform, 'version': version, 'build': build_id, 'sha256': digest,
            'name': name, 'kind': kind, 'evidence': evidence,
        }

    for path in tree.files(MAC):
        if not path.endswith('/manifest.json'):
            continue
        manifest = tree.json(path)
        ref = manifest['reference']
        if ref['application'] != 'Microsoft Word' or ref['platform'] != 'mac':
            continue
        digest = manifest['sourceSha256']
        folder = PurePosixPath(path).parent
        inspect(digest, [str(folder / 'source.docx')])
        kind = 'shared' if path in mac_shared else 'baseline'
        version, build_id = ref.get('version'), ref.get('build')
        embedded_build = re.fullmatch(r'([\d.]+) \(([\d.]+)\)', version or '')
        if embedded_build:
            version, build_id = embedded_build.groups()
        record('mac', version, build_id, digest, folder.name, kind, path)

    for case in registry:
        source = case['source']
        inspect(source['sha256'], [source['file']])
        for entry in case['windows']:
            evidence = (entry.get('drawing_reference') or entry['archive'])['file']
            record('windows', entry['word_product_version'], None, source['sha256'],
                   case['mac_case'], 'shared', evidence)

    for entry in tree.json(f'{WINDOWS}/index.json')['references']:
        directory = f"{WINDOWS}/{entry['directory']}"
        path = f"{directory}/{entry['reference']}"
        capture = tree.json(f'{directory}/capture.json')
        documents = {item['name']: item for item in capture['documents']}
        for fixture in tree.json(path)['fixtures']:
            name = fixture['name']
            digest = fixture['docx_sha256']
            source = documents.get(name, {}).get('source', '').replace('\\', '/')
            paths = [f'{directory}/inputs/{name}.docx', f'public/fixtures/{name}.docx']
            if 'public/fixtures/' in source:
                paths.append('public/fixtures/' + source.split('public/fixtures/', 1)[1])
            inspect(digest, paths)
            record('windows', entry['word_product_version'], None, digest, name, 'baseline', path)

    for capture in tree.json(f'{WINDOWS}/observations/index.json')['captures']:
        version = capture['word']['product_version']
        for document in capture['documents']:
            digest = document['source_sha256']
            aliases = document['source_aliases']
            inspect(digest, aliases)
            name = PurePosixPath(aliases[0]).stem if aliases else document['name']
            if aliases and name == 'source':
                name = PurePosixPath(aliases[0]).parent.name
            record('windows', version, None, digest, name, 'archive', capture['archive'])

    rows = sorted(records.values(), key=lambda row: (row['name'].casefold(), row['platform'],
                                                     row['version'] or '', row['build'] or ''))
    for row in rows:
        row['mode'] = modes.get(row['sha256'], 'unknown')
    if not registry or {row['platform'] for row in rows} != {'mac', 'windows'}:
        raise ValueError('Missing Word evidence for one or both platforms')
    return {'schema': 1, 'core': tree.revision, 'sharedSources': len(shared_hashes), 'rows': rows}


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--core', type=Path, default=ROOT / 'jade-core')
    parser.add_argument('--output', type=Path, default=ROOT / 'crates/jade-web/www/dashboard/data.json')
    args = parser.parse_args()
    revision = subprocess.check_output(['git', '-C', str(ROOT), 'rev-parse', 'HEAD:jade-core'], text=True).strip()
    with GitTree(args.core, revision) as tree:
        data = build(tree)
    args.output.parent.mkdir(parents=True, exist_ok=True)
    args.output.write_text(json.dumps(data, ensure_ascii=False, separators=(',', ':')) + '\n', encoding='utf-8')
    print(f"Indexed {len(data['rows'])} Word evidence rows at jade-core {revision[:12]}")


if __name__ == '__main__':
    main()
