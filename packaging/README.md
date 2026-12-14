# Native package prototypes

## Debian / Ubuntu

Build on an amd64 or arm64 Debian or Ubuntu host. Install the build tools
`dpkg-dev` and `binutils`. Pass the exact, native release binary; the
packager verifies the executable architecture and derives its glibc
requirement from the ELF. Only stable x.y.z versions are supported.

~~~sh
sh packaging/build-deb.sh ./dist/ject-x86_64-unknown-linux-gnu ./dist
sudo apt install ./dist/ject_VERSION_amd64.deb
ject --version
sudo apt remove ject
~~~

The package owns only `/usr/bin/ject` and its license; it does not modify
shell configuration, replace a user-scoped install, or run maintainer
scripts. Package-directory ownership is set to root during the rootless
build. Do not mix package-manager and script-based updates for a given
installation. If both are installed, check `command -v ject` for precedence.
Set `SOURCE_DATE_EPOCH` to the release commit time in CI. The release
workflow must test install, upgrade, and uninstall in actual amd64 and
arm64 environments before uploading these artifacts.

## Windows MSI follow-up

WiX supports native x64 and ARM64. Use declarative per-user components
and the Windows Installer Environment table to append/remove only the
managed entry in the user's PATH; avoid a custom PowerShell action.
Use architecture-specific upgrade identifiers, an explicit downgrade
block, and a stable install directory distinct from the script manager's
directory. Test on both hosted architectures with a fresh process for
PATH, MSI repair, upgrade, no unrelated PATH changes, and uninstall.
Use a pinned toolset whose terms permit the repository's use.

An unsigned MSI can be packaged without a signing service; this does
not remove SmartScreen or organizational policy restrictions. Do not
ship or advertise a native package until install and uninstall have been
verified on Windows. The existing PowerShell installer remains available.

References: [WiX toolset](https://docs.firegiant.com/wix/),
[Windows Installer Environment table](https://learn.microsoft.com/en-us/windows/win32/msi/environment-table),
[Debian dpkg-deb](https://manpages.debian.org/bookworm/dpkg/dpkg-deb.1.en.html).
