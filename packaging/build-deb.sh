#!/bin/sh
# Build around the same native binary tested by the release workflow.
set -eu
[ "$#" -eq 2 ] || { echo "Usage: $0 JECT_BINARY OUTPUT_DIRECTORY" >&2; exit 2; }
binary=$(realpath "$1")
mkdir -p "$2"
out=$(realpath "$2")
repo=$(CDPATH= cd -- "$(dirname "$0")/.." && pwd)
arch=$(dpkg --print-architecture)
case "$arch" in amd64|arm64) ;; *) echo "Unsupported Debian host: $arch" >&2; exit 1 ;; esac
version=$("$binary" --version | sed -n 's/^ject \([0-9][0-9]*\.[0-9][0-9]*\.[0-9][0-9]*\)$/\1/p')
[ -n "$version" ] || { echo 'Expected a stable Ject release executable' >&2; exit 1; }

scratch=$(mktemp -d)
trap 'rm -rf "$scratch"' EXIT
cd "$scratch"
root=debian/ject
install -Dm755 "$binary" "$root/usr/bin/ject"
install -Dm644 "$repo/LICENSE.md" "$root/usr/share/doc/ject/copyright"
mkdir -p "$root/DEBIAN"
# Inspect the actual ELF and fail if a new shared dependency appears.
machine=$(LC_ALL=C readelf -h "$binary" | sed -n 's/^ *Machine: *//p')
case "$arch:$machine" in
    amd64:*X86-64|arm64:AArch64) ;;
    *) echo "Unexpected ELF machine: $machine for $arch" >&2; exit 1 ;;
esac
glibc=$(LC_ALL=C readelf --version-info "$binary" |
    grep -oE 'GLIBC_[0-9]+(\.[0-9]+)+' | sed 's/^GLIBC_//' | sort -V | tail -n 1)
[ -n "$glibc" ] || { echo "No glibc requirement found" >&2; exit 1; }
depends="libc6 (>= $glibc)"
for name in $(LC_ALL=C readelf -d "$binary" | sed -n '/(NEEDED)/s/.*\[\(.*\)\].*/\1/p'); do
    case "$name" in
        libc.so.6|libm.so.6|libpthread.so.0|libdl.so.2|librt.so.1|ld-linux-x86-64.so.2|ld-linux-aarch64.so.1) ;;
        libgcc_s.so.1) depends="$depends, libgcc-s1" ;;
        *) echo "Unmapped shared dependency: $name" >&2; exit 1 ;;
    esac
done
cat > "$root/DEBIAN/control" <<CONTROL
Package: ject
Version: $version
Architecture: $arch
Maintainer: Ject maintainers <noreply@github.com>
Section: devel
Priority: optional
Depends: $depends
Recommends: git
Homepage: https://github.com/riffifi/ject
Description: Ject scripting language command-line tools
 Includes the Ject interpreter, REPL, package manager, and language server.
CONTROL
(cd "$root" && md5sum usr/bin/ject usr/share/doc/ject/copyright > DEBIAN/md5sums)
dpkg-deb --build --root-owner-group -Zxz "$root" "$out/ject_${version}_${arch}.deb"
