#!/bin/sh
set -eu

REPO="${ANTIDORM_REPO:-ahseyg/antidorm}"
FROM="${ANTIDORM_FROM:-}"
CUSTOM_DIR="${ANTIDORM_INSTALL_DIR:-}"

if [ -n "$CUSTOM_DIR" ]; then
    INSTALL_DIR="$CUSTOM_DIR"
    CUSTOM_OVERRIDE=1
else
    if [ -z "${HOME:-}" ]; then
        echo "antidorm install: HOME is not set." >&2
        exit 1
    fi
    INSTALL_DIR="${HOME}/.local/bin"
    CUSTOM_OVERRIDE=0
fi

WORK_DIR="$(mktemp -d)"
STAGE=''
trap 'if [ -n "$STAGE" ]; then rm -f "$STAGE"; fi; rm -rf "$WORK_DIR"' EXIT

download_file() {
    url="$1"
    out="$2"
    if command -v curl >/dev/null 2>&1; then
        curl -fsSL "$url" -o "$out"
    elif command -v wget >/dev/null 2>&1; then
        wget -qO "$out" "$url"
    else
        echo "antidorm install: curl or wget is required." >&2
        exit 1
    fi
}

sha256_file() {
    file="$1"
    if command -v sha256sum >/dev/null 2>&1; then
        sha256sum "$file" | awk '{print $1}' | tr 'A-Z' 'a-z'
    elif command -v shasum >/dev/null 2>&1; then
        shasum -a 256 "$file" | awk '{print $1}' | tr 'A-Z' 'a-z'
    else
        echo "antidorm install: sha256sum or shasum is required to verify downloads." >&2
        exit 1
    fi
}

if [ -n "$FROM" ]; then
    if [ ! -f "$FROM" ]; then
        echo "antidorm install: ANTIDORM_FROM file not found: $FROM" >&2
        exit 1
    fi
    SOURCE_BIN="$FROM"
else
    OS="$(uname -s)"
    ARCH="$(uname -m)"
    case "${OS}:${ARCH}" in
        Linux:x86_64|Linux:amd64)
            ASSET="antidorm-x86_64-unknown-linux-gnu"
            ;;
        Darwin:arm64|Darwin:aarch64)
            ASSET="antidorm-aarch64-apple-darwin"
            ;;
        *)
            echo "antidorm install: no prebuilt binary for ${OS}/${ARCH}." >&2
            echo "Build from source with Cargo or set ANTIDORM_FROM." >&2
            exit 1
            ;;
    esac

    BASE_URL="https://github.com/${REPO}/releases/latest/download"
    TMP_BIN="${WORK_DIR}/${ASSET}"
    TMP_SUM="${WORK_DIR}/${ASSET}.sha256"

    echo "Downloading ${ASSET} from ${REPO}..."
    download_file "${BASE_URL}/${ASSET}" "$TMP_BIN"
    download_file "${BASE_URL}/${ASSET}.sha256" "$TMP_SUM"

    EXPECTED="$(awk -v name="$ASSET" '
        { sub(/\r$/, "") }
        NR == 1 && length($1) == 64 && $1 ~ /^[A-Fa-f0-9]+$/ && $0 == ($1 "  " name) { hash = tolower($1) }
        END { if (NR == 1) print hash }
    ' "$TMP_SUM")"
    if [ -z "$EXPECTED" ]; then
        echo 'antidorm install: invalid SHA-256 checksum file.' >&2
        exit 1
    fi
    SOURCE_BIN="$TMP_BIN"
fi

mkdir -p "$INSTALL_DIR"
DEST="${INSTALL_DIR}/antidorm"
# Replace by rename so an update works while the old binary is still running.
STAGE="$(mktemp "${INSTALL_DIR}/.antidorm.XXXXXXXX")"
cp "$SOURCE_BIN" "$STAGE"
if [ -d "$DEST" ] || [ ! -s "$STAGE" ]; then
    echo 'antidorm install: destination is a directory or staged file is empty.' >&2
    exit 1
fi
if [ -z "$FROM" ] && [ "$(sha256_file "$STAGE")" != "$EXPECTED" ]; then
    echo 'antidorm install: SHA-256 mismatch.' >&2
    exit 1
fi
chmod 755 "$STAGE"
mv -f "$STAGE" "$DEST"
STAGE=''
echo "Installed antidorm to ${DEST}"

if [ "$CUSTOM_OVERRIDE" -eq 0 ]; then
    case ":${PATH:-}:" in
        *":${INSTALL_DIR}:"*) ;;
        *)
            echo "Note: ${INSTALL_DIR} is not in your PATH. Add it in your shell profile, e.g.:"
            echo "  export PATH=\"\$HOME/.local/bin:\$PATH\""
            ;;
    esac
fi
