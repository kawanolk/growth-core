# Optional workaround for Rust GNU hosts without a complete MinGW C toolchain.
# Dot-source from the repository root. Install ziglang in target/toolchain first.
$zig=(Resolve-Path target/toolchain/ziglang -ErrorAction Stop).Path
$rustBin=Join-Path (rustc --print sysroot) "lib/rustlib/x86_64-pc-windows-gnu/bin"
$env:PATH="$PWD/target/toolchain;$zig;$rustBin/self-contained;$env:PATH"
$env:CC="zig clang"
$env:AR=Join-Path $rustBin "llvm-ar.exe"
$env:CRATE_CC_NO_DEFAULTS="1"
$env:CFLAGS="-O2 -isystem `"$zig/lib/include`" -isystem `"$zig/lib/libc/include/any-windows-any`""
$env:CC_SHELL_ESCAPED_FLAGS="1"
$env:ZIG_GLOBAL_CACHE_DIR="$PWD/target/zig-cache"
$env:ZIG_LOCAL_CACHE_DIR="$PWD/target/zig-local"
# Forward rustc's dlltool arguments directly to Zig's llvm-dlltool.
if (!(Test-Path target/toolchain/dlltool.exe)) {
    rustc scripts/dlltool.rs -o target/toolchain/dlltool.exe
    if ($LASTEXITCODE -ne 0) { throw "Could not build dlltool wrapper" }
}
