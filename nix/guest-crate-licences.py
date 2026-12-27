#!/usr/bin/env python3
import os
import pathlib
import re
import shutil
import sys
import tomllib

TEXT = re.compile(r'^(copying|licen[cs]e|copyright|unlicen[cs]e)', re.IGNORECASE)
NOTICE = re.compile(r'^notice', re.IGNORECASE)
CODE_SUFFIXES = ('.rs', '.py', '.c', '.h')
SOURCE_REQUIRED = ('GPL', 'LGPL', 'AGPL', 'MPL', 'EPL')
OPERATORS = {'AND', 'OR', 'WITH'}


def identifiers(expression):
    return [word for word in re.findall(r'[A-Za-z0-9.+-]+', expression) if word not in OPERATORS]


def crate_directories(vendor):
    found = [pathlib.Path(directory) for directory, _, files in os.walk(vendor, followlinks=True)
             if '.cargo-checksum.json' in files]
    if not found:
        raise ValueError(f'no vendored crates in {vendor}')
    return sorted(found)


def shipped_texts(crate, named):
    texts = [path for path in crate.rglob('*') if path.is_file()
             and path.suffix not in CODE_SUFFIXES
             and (TEXT.match(path.name) or NOTICE.match(path.name) or 'LICENSES' in path.parts)]
    if named and (crate / named).is_file():
        texts.append(crate / named)
    return sorted(set(texts))


def collect(crate, output, sources, standard_texts):
    package = tomllib.loads((crate / 'Cargo.toml').read_text())['package']
    component = f'{package["name"]}-{package["version"]}'
    named = package.get('license-file')
    expression = package.get('license', '')
    texts = shipped_texts(crate, named)
    target = output / component
    target.mkdir(parents=True, exist_ok=True)
    for text in texts:
        shutil.copyfile(text, target / str(text.relative_to(crate)).replace('/', '__'))
    if not any(not NOTICE.match(text.name) for text in texts):
        wanted = identifiers(expression)
        standard = [standard_texts.get(f'{identifier.rstrip("+")}.txt') for identifier in wanted]
        if not wanted or None in standard:
            return component
        for path in standard:
            shutil.copyfile(path, target / path.name)
        authors = ', '.join(package.get('authors', []))
        (target / 'NOTICE').write_text(f'{component}\nLicence: {expression}\nAuthors: {authors}\n')
    if any(identifier.startswith(SOURCE_REQUIRED) for identifier in identifiers(expression)):
        shutil.copytree(crate, sources / component, dirs_exist_ok=True,
                        copy_function=shutil.copyfile)
    return None


def main(output, sources, spdx, vendors):
    standard_texts = {path.name: path for path in pathlib.Path(spdx).rglob('*.txt')}
    crates = [crate for vendor in vendors for crate in crate_directories(vendor)]
    missing = sorted(filter(None, (collect(crate, output, sources, standard_texts)
                                   for crate in crates)))
    if missing:
        raise ValueError(f'no licence text for the crates: {", ".join(missing)}')
    return len(crates)


if __name__ == '__main__':
    try:
        count = main(pathlib.Path(sys.argv[1]), pathlib.Path(sys.argv[2]), sys.argv[3],
                     sys.argv[4:])
    except (OSError, ValueError, KeyError) as error:
        raise SystemExit(f'crate licences: {error}') from error
    print(f'{count} crates')
