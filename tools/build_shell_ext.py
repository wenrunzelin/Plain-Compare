# -*- coding: utf-8 -*-
"""编译安装包需要的两种架构 `plaincompare_shellext.dll`。

    python tools/build_shell_ext.py --llvm-mingw <LLVM-MinGW 解压目录>
    python tools/build_shell_ext.py                 # 只编 x64（MSVC 工具链）

x64 走项目默认 toolchain（`x86_64-pc-windows-msvc`），产物 `shell-ext/target/release/`。
ARM64 走 `aarch64-pc-windows-gnullvm`：本机 VS BuildTools 只有 x86/x64 的 VC 库，
`aarch64-pc-windows-msvc` 会因缺 ARM64 的 `msvcrt.lib` 链接失败；LLVM-MinGW 自带
`aarch64-w64-mingw32-clang.exe` 与 CRT 导入库，能直接产出 ARM64 PE。
LLVM-MinGW 发布包：https://github.com/mstorsjo/llvm-mingw/releases
（国内可用 https://hk.gh-proxy.com/ 前缀加速）。

安装包按架构分开出：`ISCC.exe /DArch=x64` 只压 x64 产物，`/DArch=arm64` 只压 ARM64 产物。
"""
import argparse
import os
import struct
import subprocess
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
SHELL = ROOT / "shell-ext"
X64 = SHELL / "target" / "release" / "plaincompare_shellext.dll"
ARM64 = SHELL / "target" / "aarch64-pc-windows-gnullvm" / "release" / "plaincompare_shellext.dll"


def pe_machine(path: Path) -> int:
    with path.open("rb") as f:
        head = f.read(1024)
    off = struct.unpack_from("<I", head, 0x3C)[0]
    return struct.unpack_from("<H", head, off + 4)[0]


def build(args, env=None):
    print("+", " ".join(args), flush=True)
    subprocess.run(args, cwd=str(SHELL), env=env, check=True)


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--llvm-mingw", help="LLVM-MinGW 解压目录（含 bin/aarch64-w64-mingw32-clang.exe）")
    ap.add_argument("--skip-x64", action="store_true", help="只编 ARM64")
    a = ap.parse_args()

    if not a.skip_x64:
        build(["cargo", "build", "--release"])

    if a.llvm_mingw:
        clang = Path(a.llvm_mingw) / "bin" / "aarch64-w64-mingw32-clang.exe"
        if not clang.is_file():
            sys.exit(f"找不到 {clang}")
        env = os.environ.copy()
        env["CARGO_TARGET_AARCH64_PC_WINDOWS_GNULLVM_LINKER"] = str(clang)
        env["PATH"] = str(clang.parent) + os.pathsep + env.get("PATH", "")
        build(["cargo", "build", "--release", "--target", "aarch64-pc-windows-gnullvm"], env)

    checks = [(X64, 0x8664, "x64")]
    if a.llvm_mingw or ARM64.is_file():
        checks.append((ARM64, 0xAA64, "ARM64"))
    ok = True
    for path, want, name in checks:
        if not path.is_file():
            print(f"FAIL {name}: 产物不存在 {path}")
            ok = False
            continue
        got = pe_machine(path)
        status = "PASS" if got == want else "FAIL"
        print(f"{status} {name}: machine=0x{got:04x} size={path.stat().st_size} {path}")
        ok &= got == want
    sys.exit(0 if ok else 1)


if __name__ == "__main__":
    main()
