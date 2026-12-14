#!/usr/bin/env bash
# Native package-manager lifecycle. Run only on a disposable Ubuntu CI runner.
set -euo pipefail
[[ "${CI:-}" == true && "${GITHUB_ACTIONS:-}" == true ]] || {
    echo 'This test installs a system package and only runs on disposable GitHub runners.' >&2
    exit 2
}
[[ $# -eq 1 ]]
file="$(realpath "$1")"
version=$(dpkg-deb -f "$file" Version)
[[ $(dpkg-deb -f "$file" Package) == ject ]]
[[ $(dpkg-deb -f "$file" Architecture) == "$(dpkg --print-architecture)" ]]
if dpkg-query -W -f='${db:Status-Status}' ject 2>/dev/null | grep -qx installed; then
    echo 'An existing Ject package must not be changed by this test.' >&2
    exit 2
fi
[[ ! -e /usr/bin/ject && ! -L /usr/bin/ject ]]
scratch=$(mktemp -d)
cleanup() {
    sudo -n dpkg --purge ject >/dev/null 2>&1 || true
    rm -rf "$scratch"
}
trap cleanup EXIT
sudo -n apt-get install -y --no-install-recommends "$file"
[[ $(/usr/bin/ject --version) == "ject $version" ]]
[[ $(dpkg-query -W -f='${Version}' ject) == "$version" ]]
(
    cd "$scratch"
    /usr/bin/ject init
    /usr/bin/ject check
    /usr/bin/ject run | tee ject.out
    test -s ject.out
    printf '%s\n' '21 * 2' 'exit' | JECT_REPL_HISTORY= /usr/bin/ject repl | grep '42$'
)
sudo -n apt-get purge -y ject
[[ ! -e /usr/bin/ject && ! -L /usr/bin/ject ]]
[[ -s "$scratch/Ject.toml" ]]
echo "Debian package install, project run, REPL and uninstall passed."
