# Check every download against the version in the page metadata.
set -eu
page="$SITE/index.html"
version=$(sed -n 's/.*"softwareVersion": "\([0-9.]*\)".*/\1/p' "$page")
test -n "$version"
base="https://github.com/BatchRouter/FileWiz/releases/download/v$version"
for file in \
    FileWiz-Setup.ewz \
    FileWiz-windows-x64.zip \
    FileWiz-windows-arm64.zip \
    filewiz-windows-x64-setup.exe \
    filewiz-windows-arm64-setup.exe \
    filewiz-linux-x64.deb \
    filewiz-linux-x64.rpm \
    filewiz-linux-x64.AppImage \
    FileWiz-linux-x64.tar.gz \
    install.sh \
    install.ps1 \
    SHA256SUMS
do
    grep -Fq "$base/$file" "$page" || { echo "Missing download for $file at v$version" >&2; exit 1; }
done
