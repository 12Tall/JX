"""Build the fixed Win64 ABI test clients with MinGW, independently of PE emission."""
from pathlib import Path
import re
import shutil
import subprocess
import tempfile

SOURCES = Path(__file__).resolve().with_suffix('')
TEST = 'machine::x64::windows::abi_probe::win64_i32_leaf'
ARTIFACTS = ('abi-static.exe', 'abi-dynamic.exe', 'jx-abi.dll')


def leaf_code():
    result = subprocess.run(
        ['cargo', 'test', '--offline', '--locked', '--bin', 'jx', '--',
         TEST, '--exact', '--nocapture', '--quiet'],
        cwd=SOURCES.parents[1], check=True, stdout=subprocess.PIPE, text=True,
    )
    records = re.findall(r'^JX_WIN64_I32=([0-9a-f]+)$', result.stdout, re.MULTILINE)
    if len(records) != 1:
        raise RuntimeError('expected exactly one compiled JX leaf')
    return bytes.fromhex(records[0])


def build(directory: Path, cc: str):
    """Link the same object directly and through a DLL and its import library."""
    if any((directory / name).exists() for name in ARTIFACTS):
        raise FileExistsError('ABI fixture already exists')
    compiler = shutil.which(cc)
    if not compiler:
        raise FileNotFoundError(cc)
    compiler = Path(compiler).absolute()
    with tempfile.TemporaryDirectory() as tmp:
        work = Path(tmp)

        def compile_with(*args):
            subprocess.run([compiler, *args], cwd=work, check=True, timeout=60)

        (work / 'leaf.bin').write_bytes(leaf_code())
        compile_with('-c', SOURCES / 'bridge.S', '-o', 'bridge.o')
        deterministic = '-Wl,--no-insert-timestamp'
        client = ['-O2', '-Wall', '-Werror', deterministic, SOURCES / 'client.c']
        compile_with(*client, 'bridge.o', '-o', 'abi-static.exe')
        (work / 'bridge.def').write_text('EXPORTS\n    jx_mix\n', encoding='ascii')
        compile_with('-shared', deterministic, 'bridge.o', 'bridge.def', '-Wl,--out-implib,bridge.a',
                     '-o', 'jx-abi.dll')
        compile_with(*client, '-DIMPORT_BRIDGE', 'bridge.a', '-o', 'abi-dynamic.exe')
        for name in ARTIFACTS:
            shutil.copyfile(work / name, directory / name)
