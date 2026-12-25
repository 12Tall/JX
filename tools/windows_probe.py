"""Build a source-free Windows x64 test bundle on Linux, then run on Windows or Wine."""
import argparse
import hashlib
import json
import os
from pathlib import Path
import platform
import struct
import subprocess
import tempfile

PROGRAMS = frozenset(name + '.exe' for name in (
    'arithmetic branch calls remainder overflow globals output loop tail depth '
    'samples methods borrow dispatch growth index store empty clamp absolute '
    'multiply shift decimal utf8 wide large_frame mixed_frames cleanup cells fields'
).split())
CLIENTS = ('abi-static.exe', 'abi-dynamic.exe')


def digest(data):
    return hashlib.sha256(data).hexdigest()


def check(ok, message):
    if not ok:
        raise ValueError(message)


REPOSITORY = Path(__file__).resolve().parents[1]


def check_wine_prefix(env=os.environ):
    """Keep the Wine prefix out of the repository.

    Wine maps drive Z: to / and the user folders to $HOME with symlinks; inside the repository
    they lead any recursive file watcher or search over the whole machine.
    """
    prefix = Path(env.get('WINEPREFIX') or Path.home() / '.wine').expanduser().resolve()
    check(prefix != REPOSITORY and REPOSITORY not in prefix.parents,
          f'WINEPREFIX {prefix} must stay outside the repository; use e.g. ~/.cache/jx-wine')


def inspect_pe(image):
    """Check every address fixup, including relocations beyond the first page."""
    pe = struct.unpack_from('<I', image, 60)[0]
    check(image[:2] == b'MZ' and image[pe:pe + 6] == b'PE\0\0d\x86', 'expected AMD64 PE')
    opt = pe + 24
    check(struct.unpack_from('<H', image, opt)[0] == 0x20b, 'expected PE32+')
    base = struct.unpack_from('<Q', image, opt + 24)[0]
    sections = {}
    for i in range(struct.unpack_from('<H', image, pe + 6)[0]):
        name, size, rva, raw, offset = struct.unpack_from('<8sIIII', image, opt + 240 + 40 * i)
        check(offset + raw <= len(image), 'truncated section')
        sections[name.rstrip(b'\0')] = (rva, size, image[offset:offset + raw])
    text, size, code = sections[b'.text']
    arena, limit, _ = sections[b'.bss']
    start, total, table = sections[b'.reloc']
    check(struct.unpack_from('<II', image, opt + 112 + 5 * 8) == (start, total), 'reloc directory')
    check(0 < total <= len(table), 'empty or truncated relocation list')
    pos = 0
    sites = set()
    while pos < total:
        page, length = struct.unpack_from('<II', table, pos)
        check(page % 4096 == 0 and length >= 12 and length % 4 == 0 and pos + length <= total,
              'invalid relocation block')
        for word, in struct.iter_unpack('<H', table[pos + 8:pos + length]):
            if word == 0:
                continue
            at = page + (word & 4095) - text
            check(word >> 12 == 10 and 2 <= at <= size - 8 and at not in sites, 'invalid DIR64')
            sites.add(at)
            address = struct.unpack_from('<Q', code, at)[0]
            check(base + arena <= address <= base + arena + limit, 'pointer outside arena')
        pos += length
    check(len(sites) >= 2, 'missing base and limit')
    return len(sites)


def large_frame_case(Case):
    params = ','.join(f'a{i}:i32' for i in range(16385))
    values = ['0'] * 16385
    values[-1] = '42'
    source = f'fn wide({params}):i32 => a16384\nprint(wide({",".join(values)}))\n'
    return Case('large_frame', source, b'42\n')


def mixed_frames_case(Case):
    params = ','.join(f'a{i}:i32' for i in range(16385))
    values = ','.join('0' for _ in range(16385))
    small = f'fn small(n:i32):i32 => n==0 ? 0 : 1+big(n-1,{values})'
    source = (f'fn big(n:i32,{params}):i32 => n==0 ? 0 : 1+small(n-1)\n'
              f'{small}\nprint(big(1023,{values}))\nprint(big(1024,{values}))\n')
    column = small.index('big(') + 1
    stderr = f'main.jx:2:{column}: call depth exceeded\n'.encode()
    return Case('mixed_frames', source, b'1023\n', stderr)


def cases():
    from aarch64_probe import CASES, Case
    yield from CASES
    yield Case('decimal', 'print(-0.0, 1.25, 1.0000000000000002, 1/0)\n',
               b'0 1.25 1.0000000000000002 Infinity\n')
    yield Case('utf8', 'print("JX", "中文", "🙂", "中文".length)\n',
               'JX 中文 🙂 2\n'.encode())
    yield Case('wide', 'fn last(a:i32,b:i32,c:i32,d:i32,e:i32,f:i32,g:i32,h:f64):f64 {'
               'return a+b+c+d+e+f+g+h}\nprint(last(1,2,3,4,5,6,7,0.5))\n', b'28.5\n')
    yield large_frame_case(Case)
    yield mixed_frames_case(Case)
    yield Case('cleanup', 'fn note(n:i32):i32 {print(n)\nreturn n}\n'
               'fn outer(n:i32):i32 {defer note(11)\nerrdefer print(22)\nreturn 7%n}\n'
               'print(outer(2))\nprint(outer(0))\n', b'11\n1\n22\n11\n',
               b'main.jx:5:9: remainder by zero\n')
    # Touch globals on several pages and cross the low 32-bit address limit
    # at the preferred PE base. Check that each use has a relocation.
    yield Case('cells', ''.join(f'let n{i}:i32={i}\n' for i in range(300)) +
               'fn inc(x:i32):i32 {\n' + ''.join(f'n{i}=n{i}+x\n' for i in range(300)) +
               'return n299}\nprint(inc(1),n0,n147,n299)\n', b'300 1 148 300\n')
    # Fields of both widths: a wrong offset or a half-stored f64 is visible.
    yield Case('fields', 'class P(a:i32, x:f64, b:bool, y:f64) {\n'
               'sum():f64 => this.x+this.y}\nstruct S {v:f64, n:i32}\n'
               'const p=P(7,1.1,true,-2.3)\nconst s=S {v:0.1, n:9}\n'
               'print(p.a,p.x,p.b,p.y,p.sum(),s.v,s.n)\np.x=p.y*3.0\np.y+=s.v\n'
               'p.a=8\ns.v/=3\nprint(p.a,p.x,p.b,p.y,p.sum(),s.v,s.n)\n',
               b'7 1.1 true -2.3 -1.1999999999999997 0.1 9\n'
               b'8 -6.8999999999999995 true -2.1999999999999997 -9.1 0.03333333333333333 9\n')


def outcome(result):
    return dict(status=result.returncode, stdout=result.stdout.decode('utf-8'),
                stderr=result.stderr.decode('utf-8'))


def build(jx, directory, cc=None):
    from backend_probe import run
    directory.mkdir()
    before = digest(jx.read_bytes())
    rows = {}
    for case in cases():
        with tempfile.TemporaryDirectory() as tmp:
            cwd = Path(tmp)
            source = case.source.encode()
            (cwd / 'main.jx').write_bytes(source)
            vm, _ = run([jx, 'run', 'main.jx'], cwd)
            expected = (int(bool(case.stderr)), case.stdout, case.stderr)
            check((vm.returncode, vm.stdout, vm.stderr) == expected, f'{case.name}: VM {vm!r}')
            app = directory / (case.name + '.exe')
            result, _ = run([jx, 'build', 'main.jx', '--backend=jx', '--target=x86_64-windows',
                             '-o', app], cwd)
            check((result.returncode, result.stdout, result.stderr) == (0, b'', b''),
                  f'{case.name}: build {result!r}')
            image = app.read_bytes()
            rows[app.name] = dict(expected=outcome(vm), sha256=digest(image),
                                  source_sha256=digest(source), dir64=inspect_pe(image))
    check(rows.keys() == PROGRAMS, 'unexpected JX case set')
    check(rows['cells.exe']['dir64'] >= 900, 'missing global relocations')
    check(before == digest(jx.read_bytes()), 'compiler changed during probe')
    manifest = dict(cli_sha256=before, cases=rows)
    if cc:
        import windows_abi
        windows_abi.build(directory, cc)
        for name in CLIENTS:
            rows[name] = dict(expected=dict(status=0, stdout='', stderr=''),
                              sha256=digest((directory / name).read_bytes()))
        manifest['dll_sha256'] = digest((directory / 'jx-abi.dll').read_bytes())
    (directory / 'manifest.json').write_text(json.dumps(manifest, indent=2), encoding='utf-8')
    print(f'prepared {len(rows)} programs')


def verify(directory, wine=None, require_abi=False):
    if wine is None:
        check(os.name == 'nt' and platform.machine().lower() in ('amd64', 'x86_64'),
              'native verification requires Windows x64, or use --wine on Linux')
        import ctypes
        check(not hasattr(ctypes.windll.ntdll, 'wine_get_version'), 'use --wine for Wine runs')
    else:
        check_wine_prefix()
    raw = (directory / 'manifest.json').read_bytes()
    manifest = json.loads(raw)
    rows = manifest['cases']
    abi = 'dll_sha256' in manifest
    check(abi or not require_abi, 'missing C ABI fixtures')
    check(rows.keys() == PROGRAMS.union(CLIENTS if abi else ()), 'incomplete case set')
    names = set(rows) | {'manifest.json'}
    if 'dll_sha256' in manifest:
        names.add('jx-abi.dll')
        dll = directory / 'jx-abi.dll'
        check(not dll.is_symlink() and digest(dll.read_bytes()) == manifest['dll_sha256'], 'DLL mismatch')
    check(rows and names == {p.name for p in directory.iterdir()}, 'unexpected bundle contents')
    for name, case in rows.items():
        app = directory / name
        check(not app.is_symlink(), f'{name}: unexpected symlink')
        image = app.read_bytes()
        check(digest(image) == case['sha256'], f'{name}: file changed')
        if name in PROGRAMS:
            check(inspect_pe(image) == case['dir64'], f'{name}: relocation count changed')
    runner = dict(platform=platform.platform(), mode='wine' if wine else 'windows')
    if wine:
        runner.update(version=subprocess.check_output([wine, '--version'], text=True).strip(),
                      sha256=digest(wine.read_bytes()))
    observed = {}
    for name, case in rows.items():
        program = directory / name
        command = [wine, program] if wine else [program]
        # Wine services can outlive the program and hold inherited pipe
        # handles. Read the files once the program exits, without waiting
        # for an unrelated helper to close a pipe.
        with tempfile.TemporaryFile() as stdout, tempfile.TemporaryFile() as stderr:
            result = subprocess.run(command, cwd=directory, stdin=subprocess.DEVNULL,
                                    stdout=stdout, stderr=stderr, timeout=60)
            stdout.seek(0)
            stderr.seek(0)
            result.stdout = stdout.read()
            result.stderr = stderr.read()
        observed[name] = outcome(result)
        print(name, result.returncode, flush=True)
        check(observed[name] == case['expected'], f'{name}: {result!r}')
    return dict(cli_sha256=manifest['cli_sha256'], manifest_sha256=digest(raw), runner=runner,
                cases=observed, counts=dict(match=len(observed)))


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    sub = parser.add_subparsers(dest='mode', required=True)
    prepare = sub.add_parser('build')
    prepare.add_argument('--jx', required=True, type=Path)
    prepare.add_argument('--cc', help='optional MinGW-w64 compiler for C ABI fixtures')
    run = sub.add_parser('run')
    run.add_argument('--wine', type=Path)
    run.add_argument('--require-abi', action='store_true', help='require both Win64 C clients')
    run.add_argument('--out', type=Path, required=True)
    for action in (prepare, run):
        action.add_argument('--bundle', required=True, type=Path)
    args = parser.parse_args()
    try:
        directory = args.bundle.resolve()
        if args.mode == 'build':
            build(args.jx.resolve(strict=True), directory, args.cc)
        else:
            report = verify(directory, args.wine.resolve(strict=True) if args.wine else None,
                            args.require_abi)
            with args.out.open('x', encoding='utf-8') as out:
                json.dump(report, out, indent=2)
                out.write('\n')
            print(report['runner']['mode'], report['counts'])
    except (ValueError, OSError, KeyError, struct.error, subprocess.SubprocessError) as error:
        parser.exit(1, f'Windows probe failed: {error}\n')


if __name__ == '__main__':
    main()
