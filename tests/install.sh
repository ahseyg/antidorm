#!/bin/sh
set -eu
root=$(mktemp -d)
trap 'rm -rf "$root"' EXIT
export ANTIDORM_INSTALL_DIR="$root/bin dir"
export ANTIDORM_FROM="${1:-target/release/antidorm}"
dest="$ANTIDORM_INSTALL_DIR/antidorm"
sh install.sh
cmp "$ANTIDORM_FROM" "$dest"
: > "$root/empty"
if ANTIDORM_FROM="$root/empty" sh install.sh; then exit 1; fi
cmp "$ANTIDORM_FROM" "$dest"
printf 'unrelated' > "$dest.new"
cp "$dest.new" "$root/original"
printf 'previous' > "$dest"
sh install.sh
cmp "$ANTIDORM_FROM" "$dest"
cmp "$root/original" "$dest.new"
mkdir -p "$root/collision/antidorm"
if ANTIDORM_INSTALL_DIR="$root/collision" sh install.sh; then exit 1; fi
test -z "$(ls -A "$root/collision/antidorm")"
# Exercise the download path with local bytes only, in a separate shell so
# set -e and the installer's cleanup trap behave as in a normal invocation.
export fixture="$ANTIDORM_FROM"
if command -v sha256sum >/dev/null 2>&1; then
    digest=$(sha256sum "$fixture" | awk '{print $1}')
else
    digest=$(shasum -a 256 "$fixture" | awk '{print $1}')
fi
export digest
install_case() {
    ANTIDORM_FROM='' scenario="$1" sh -ec '
        uname() { case "$1" in -s) echo Linux;; -m) echo x86_64;; esac; }
        curl() {
            case "$2" in
                *.sha256)
                    name=antidorm-x86_64-unknown-linux-gnu
                    case "$scenario" in
                        interrupted) return 1;;
                        wrong) digest=$(printf "%064d" 0);;
                        name) name=other;;
                    esac
                    printf "%s  %s\n" "$digest" "$name" > "$4" ;;
                *) cp "$fixture" "$4" ;;
            esac
        }
        . ./install.sh
    '
}
cp "$root/original" "$dest"
for failure in interrupted wrong name; do
    if install_case "$failure"; then exit 1; fi
    cmp "$root/original" "$dest"
done
install_case valid
cmp "$fixture" "$dest"
for stage in "$ANTIDORM_INSTALL_DIR"/.antidorm.*; do test ! -f "$stage"; done
echo 'Unix installer checks passed'
