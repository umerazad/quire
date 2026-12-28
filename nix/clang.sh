#!/usr/bin/env bash
# `clang` in the dev shell. Windows targets go to LLVM's clang: ring builds ARM64 Windows
# code with plain clang, but cargo-xwin's CFLAGS spell include folders clang-cl's way
# (`/imsvc <dir>`), so those become `-isystem <dir>`. Every other call goes to the host's clang:
# Xcode's on a Mac, Nix's on Linux.
case " $* " in
  *windows-msvc*) ;;
  *) exec @host@/bin/clang "$@" ;;
esac
args=()
for arg in "$@"; do
  if [ "$arg" = /imsvc ]; then args+=(-isystem); else args+=("$arg"); fi
done
exec @llvm@/bin/clang "${args[@]}"
