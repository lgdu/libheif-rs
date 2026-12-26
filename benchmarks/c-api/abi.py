#!/usr/bin/env python3
# SPDX-License-Identifier: LGPL-3.0-or-later
"""Probe the installed libheif 1.23.7 C ABI on Linux x86-64 or AArch64.

Install tools/compatibility/requirements.txt, then run with --check. libclang
reads the installed C headers. A separate GCC compilation checks its findings
and links against the actual library. For --rust-library the same subset
executable loads each DSO. Its reference signatures come from C headers.
Address resolution alone cannot prove that Rust uses these signatures.
Use the Rust layout test and C client for the supported subset.
"""

import argparse
from collections import Counter
import csv
import os
import platform
from pathlib import Path
import subprocess

from clang import cindex as ci


ROOT = Path(__file__).resolve().parents[2]
DOCS = ROOT / 'docs'
SYMBOL_COLUMNS = 'name elf_type binding visibility object_bytes header signature'
LAYOUT_COLUMNS = 'kind name declaration size align offset value'
KINDS = {'C 函数': 'FUNC', 'C 数据': 'OBJECT'}
EXCLUDED = {'扩展声明': 'extension', '实验函数': 'experimental'}


def require(condition, message):
    if not condition:
        raise ValueError(message)


def run(*args):
    return subprocess.check_output(args, text=True, env={**os.environ, 'LC_ALL': 'C'})


def save(work, file, columns, rows, check):
    path = work / file
    with path.open('w', newline='') as stream:
        writer = csv.writer(stream, lineterminator='\n')
        writer.writerow(columns.split())
        writer.writerows(sorted(rows))
    if check:
        require(path.read_bytes() == (DOCS / file).read_bytes(), f'{file} has changed')


def native_elf(path):
    # Check e_ident, e_type and e_machine before loading either provider.
    # Both targets have the same LP64 public layout, but different machine IDs.
    machines = {'x86_64': 62, 'aarch64': 183}
    host = platform.machine()
    require(platform.system() == 'Linux' and host in machines, f'unsupported ABI host: {host}')
    with path.open('rb') as stream:
        head = stream.read(64)
    require(len(head) == 64 and head[:7] == b'\x7fELF\x02\x01\x01'
            and int.from_bytes(head[16:18], 'little') == 3
            and int.from_bytes(head[18:20], 'little') == machines[host],
            f'{path}: expected a native {host} little-endian ELF64 shared object')
    return host


def exports(library):
    native_elf(library)
    dynamic = run('readelf', '-dW', library).splitlines()
    sonames = [s for s in dynamic if '(SONAME)' in s]
    require(len(sonames) == 1 and '[libheif.so.1]' in sonames[0], f'{library}: wrong SONAME')
    symbols = {}
    for line in run('readelf', '--dyn-syms', '-W', library).splitlines():
        fields = line.split()
        if len(fields) < 8 or fields[6] == 'UND' or not fields[7].startswith('heif_'):
            continue
        _, _, size, kind, binding, visibility, _, name = fields[:8]
        require(name not in symbols, f'duplicate symbol {name}')
        # Instruction sizes depend on the optimizer. The data object size is ABI.
        symbols[name] = kind, binding, visibility, int(size) if kind == 'OBJECT' else ''
    require(symbols, f'{library}: no public heif_* symbols')
    return symbols


def inventory(work, check):
    with (DOCS / 'compatibility/api.csv').open() as stream:
        rows = list(csv.DictReader(stream))
    stable = {r['条目']: KINDS[r['类别']] for r in rows if r['类别'] in KINDS}
    other = [(r['条目'], EXCLUDED[r['类别']], r['模块'], r['上游声明或范围'])
             for r in rows if r['类别'] in EXCLUDED]
    require(len(stable) == 466 and len(other) == 21 and len(rows) == 487,
            'public API inventory changed')
    save(work, 'c-abi-excluded.csv', 'name kind module declaration', other, check)
    return stable


def parse_headers(include, work):
    directory = include / 'libheif'
    names = {'heif.h'} | {p.name for p in directory.glob('heif_*.h')
                          if p.name not in {'heif_cxx.h', 'heif_experimental.h'}}
    headers = ''.join(f'#include <libheif/{n}>\n' for n in sorted(names))
    with (DOCS / 'compatibility/types.csv').open() as stream:
        macros = [r['条目'] for r in csv.DictReader(stream) if r['类别'] == 'C 宏']
    require(len(macros) == 84, 'public macro list changed')
    for macro in macros:
        require(macro.isidentifier() and macro.isascii(), macro)
        headers += f'#ifndef {macro}\n#error "missing public macro: {macro}"\n#endif\n'
    source = work / 'headers.c'
    source.write_text(headers)
    args = ['-std=gnu11', f'-I{include}', '-isystem', run('gcc', '-print-file-name=include').strip()]
    unit = ci.Index.create().parse(str(source), args=args)
    errors = [str(d) for d in unit.diagnostics if d.severity >= ci.Diagnostic.Error]
    require(not errors, '\n'.join(errors))
    return headers, [c for c in unit.cursor.get_children()
                     if c.location.file and Path(c.location.file.name).parent == directory]


def fields(record, prefix='', base=0):
    """Offsets include the parent, including the unnamed encoder parameter union."""
    for field in record.get_fields():
        bits = field.get_field_offsetof()
        require(bits >= 0 and bits % 8 == 0 and not field.is_bitfield(), field.spelling)
        offset = base + bits // 8
        typ = field.type
        anonymous = typ.get_canonical().kind == ci.TypeKind.RECORD and typ.get_declaration().is_anonymous()
        if anonymous and typ.get_declaration().kind == ci.CursorKind.UNION_DECL:
            # The union has no member name. Its alternatives are directly addressable.
            yield from fields(typ, prefix, offset)
            continue
        name = prefix + field.spelling
        callback = (typ.kind == ci.TypeKind.POINTER and
                    typ.get_pointee().kind in (ci.TypeKind.FUNCTIONPROTO, ci.TypeKind.FUNCTIONNOPROTO))
        yield 'callback' if callback else 'field', name, typ, offset, anonymous
        if anonymous:
            yield from fields(typ, name + '.', offset)


def layouts(cursors, assertions):
    def check(test, label):
        assertions.append(f'_Static_assert(({test}), "{label}");')

    def sized(kind, name, typ, code, offset='', declaration=None):
        size, align = typ.get_size(), typ.get_align()
        require(size > 0 and align > 0, f'incomplete type {name}')
        check(f'sizeof({code}) == {size} && _Alignof({code}) == {align}', name)
        return kind, name, declaration or typ.spelling, size, align, offset, ''

    seen = set()
    for cursor in cursors:
        kind, name, typ = cursor.kind.name, cursor.spelling, cursor.type
        if kind == 'TYPEDEF_DECL':
            underlying = cursor.underlying_typedef_type
            if underlying.get_declaration().spelling != name:
                yield sized('alias', name, typ, name, declaration=underlying.spelling)
                check(f'__builtin_types_compatible_p({name}, {underlying.spelling})', name)
        elif kind == 'ENUM_DECL' and cursor.is_definition():
            underlying = cursor.enum_type.spelling
            yield sized('enum', name, typ, typ.spelling, declaration=underlying)
            check(f'__builtin_types_compatible_p({typ.spelling}, {underlying})', name)
            for entry in cursor.get_children():
                if entry.kind == ci.CursorKind.ENUM_CONSTANT_DECL:
                    value = entry.enum_value
                    check(f'(long long){entry.spelling} == {value}LL', entry.spelling)
                    yield 'constant', entry.spelling, name, '', '', '', str(value)
        elif kind == 'STRUCT_DECL' and name not in seen:
            seen.add(name)
            if typ.get_size() < 0:
                # An opaque struct exposes only a pointer ABI.
                code = typ.spelling + ' *'
                check(f'sizeof({code}) == 8 && _Alignof({code}) == 8', name)
                yield 'opaque-pointer', name, code, 8, 8, '', ''
                continue
            yield sized('struct', name, typ, typ.spelling)
            for tag, field, t, offset, anonymous in fields(typ):
                label = f'{name}.{field}'
                code = f'__typeof__((({typ.spelling}*)0)->{field})'
                check(f'offsetof({typ.spelling}, {field}) == {offset}', label)
                if not anonymous:
                    check(f'__builtin_types_compatible_p({code}, {t.spelling})', label)
                yield sized(tag, label, t, code, offset, 'anonymous struct' if anonymous else None)


def symbols(cursors, elf, expected, assertions):
    require(set(elf) == set(expected), f'reference export drift: {sorted(set(elf) ^ set(expected))}')
    declarations = {c.spelling: c for c in cursors
                    if c.kind.name == 'FUNCTION_DECL' or
                    (c.kind.name == 'VAR_DECL' and c.spelling in expected)}
    require(set(expected) == set(declarations), 'reference and installed C header names differ')
    for name in sorted(expected):
        c = declarations[name]
        kind = 'FUNC' if c.kind.name == 'FUNCTION_DECL' else 'OBJECT'
        data_size = c.type.get_size() if kind == 'OBJECT' else ''
        require(expected[name] == kind and elf[name] == (kind, 'GLOBAL', 'DEFAULT', data_size),
                f'ELF declaration mismatch for {name}: {elf[name]}')
        signature = c.type.spelling
        assertions.append(f'_Static_assert(__builtin_types_compatible_p(__typeof__({name}), '
                          f'{signature}), "{name}");')
        yield name, *elf[name], Path(c.location.file.name).name, signature


def compile_probe(work, include, library, headers, assertions, names, stem):
    # Both probes link exclusively against the reference. Even the subset
    # probe for Rust uses the original installed headers and libheif.so.
    source, executable = work / (stem + '.c'), work / stem
    references = ',\n'.join(f'    (const void *)&{name}' for name in sorted(names))
    source.write_text('#define _GNU_SOURCE\n#include <stddef.h>\n#include <string.h>\n'
                      '#include <dlfcn.h>\n#include <sys/stat.h>\n' + headers +
                      '\n'.join(assertions) + '''
static const void *const symbols[] = {
''' + references + '''
};
int main(int argc, char **argv) {
    struct stat expected;
    if (argc != 2 || stat(argv[1], &expected)) return 1;
    for (size_t i = 0; i < sizeof(symbols) / sizeof(symbols[0]); i++) {
        Dl_info info;
        struct stat actual;
        if (!dladdr(symbols[i], &info) || !info.dli_fname ||
            stat(info.dli_fname, &actual) || actual.st_dev != expected.st_dev ||
            actual.st_ino != expected.st_ino) return 2;
    }
    if (strcmp(heif_get_version(), "1.23.7") ||
        strcmp(LIBHEIF_VERSION, "1.23.7") ||
        heif_get_version_number() != LIBHEIF_NUMERIC_VERSION) return 3;
    if (heif_error_success.code != heif_error_Ok ||
        heif_error_success.subcode != heif_suberror_Unspecified) return 4;
    return 0;
}
''')
    run('gcc', '-std=gnu11', '-Werror', '-Wno-deprecated-declarations', '-fPIC',
        f'-I{include}', source, library, '-Wl,-z,now', '-ldl', '-o', executable)
    imports = set()
    for line in run('readelf', '--dyn-syms', '-W', executable).splitlines():
        fields = line.split()
        if len(fields) >= 8 and fields[6] == 'UND' and fields[7].startswith('heif_'):
            imports.add(fields[7])
    require(imports == set(names), f'probe imports differ: {sorted(imports ^ set(names))}')
    return executable


def exercise(executable, library):
    # Same SONAME for both libraries. Pin the directory then verify the device
    # and inode of every resolved address inside the running client.
    soname = library.parent / 'libheif.so.1'
    require(soname.samefile(library), f'{soname} must point to {library}')
    env = os.environ.copy()
    env['LD_LIBRARY_PATH'] = os.pathsep.join(filter(None, [str(library.parent), env.get('LD_LIBRARY_PATH')]))
    subprocess.run([executable, library], env=env, check=True)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--prefix', type=Path, default=ROOT / 'target/libheif-bench/install')
    parser.add_argument('--work', type=Path, default=ROOT / 'target/c-api/abi')
    parser.add_argument('--check', action='store_true')
    parser.add_argument('--rust-library', type=Path, help='run the reference-linked subset probe against both DSOs')
    args = parser.parse_args()
    work, prefix = args.work.resolve(), args.prefix.resolve()
    require(work != DOCS, 'use a separate output directory')
    work.mkdir(parents=True, exist_ok=True)
    include, library = prefix / 'include', prefix / 'lib/libheif.so'
    print('Native ABI:', platform.machine())
    elf = exports(library)
    expected = inventory(work, args.check)
    headers, cursors = parse_headers(include, work)
    assertions = []
    api = list(symbols(cursors, elf, expected, assertions))
    layout = list(layouts(cursors, assertions))
    require(len({r[1] for r in layout}) == len(layout), 'duplicate layout names')
    exercise(compile_probe(work, include, library, headers, assertions, elf, 'probe'), library)
    save(work, 'c-abi-symbols.csv', SYMBOL_COLUMNS, api, args.check)
    save(work, 'c-abi-layout.csv', LAYOUT_COLUMNS, layout, args.check)
    print('Reference', Counter(expected.values()), 'layout', Counter(r[0] for r in layout))
    if args.rust_library:
        rust_library = args.rust_library.absolute()
        require(not rust_library.samefile(library), 'expected a separate Rust library')
        rust = exports(rust_library)
        require(elf.keys() == rust.keys(), f'Rust export drift: {sorted(elf.keys() ^ rust.keys())}')
        for name, record in rust.items():
            require(elf.get(name) == record, f'unknown or incompatible Rust export {name}: {record}')
        subset = compile_probe(work, include, library, headers, assertions, rust, 'subset')
        exercise(subset, library)
        exercise(subset, rust_library)
        save(work, 'c-abi-rust.csv', SYMBOL_COLUMNS.replace('signature', 'reference_signature'),
             [r for r in api if r[0] in rust], args.check)
        print(f'{len(rust)}/{len(elf)} Rust exports matching names, kinds, visibility and data size')


if __name__ == '__main__':
    main()
