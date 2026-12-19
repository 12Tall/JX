#!/bin/sh
# JX Installer
# Usage:
#   curl -fsSL https://raw.githubusercontent.com/12Tall/JX/master/install.sh | bash
# Or:
#   curl -fsSL https://raw.githubusercontent.com/12Tall/JX/master/install.sh | bash -s -- --dir ~/.local/bin

set -eu

REPO="12Tall/JX"
INSTALL_DIR="${JX_INSTALL_DIR:-$HOME/.local/bin}"
TARGET_VERSION="${JX_VERSION:-latest}"

print_help() {
    cat <<EOF
JX Installer

Usage:
  install.sh [options]

Options:
  -d, --dir DIR        Installation directory (default: ~/.local/bin, or \$JX_INSTALL_DIR)
  -v, --version VER    Version to install, e.g. v0.1.1 (default: latest, or \$JX_VERSION)
  -h, --help           Show this help message
EOF
}

while [ $# -gt 0 ]; do
    case "$1" in
        -d|--dir)
            INSTALL_DIR="$2"
            shift 2
            ;;
        -v|--version)
            TARGET_VERSION="$2"
            shift 2
            ;;
        -h|--help)
            print_help
            exit 0
            ;;
        *)
            echo "Error: unknown argument '$1'" >&2
            print_help >&2
            exit 1
            ;;
    esac
done

# Architecture & OS Check
OS="$(uname -s)"
ARCH="$(uname -m)"

if [ "$OS" != "Linux" ]; then
    echo "Error: JX currently only supports Linux (detected: $OS)." >&2
    echo "Other platforms will be supported in future releases." >&2
    exit 1
fi

if [ "$ARCH" != "x86_64" ] && [ "$ARCH" != "amd64" ]; then
    echo "Error: JX currently only supports Linux x86_64 (detected: $ARCH)." >&2
    exit 1
fi

# Required tools check
for tool in curl tar; do
    if ! command -v "$tool" >/dev/null 2>&1; then
        echo "Error: required command '$tool' is not installed." >&2
        exit 1
    fi
done

if command -v sha256sum >/dev/null 2>&1; then
    HASH_CMD="sha256sum"
elif command -v shasum >/dev/null 2>&1; then
    HASH_CMD="shasum -a 256"
else
    echo "Error: neither 'sha256sum' nor 'shasum' is available." >&2
    exit 1
fi

# Determine download URL
if [ "$TARGET_VERSION" = "latest" ]; then
    BASE_URL="https://github.com/$REPO/releases/latest/download"
else
    # Ensure tag starts with v if numeric
    case "$TARGET_VERSION" in
        [0-9]*) TARGET_VERSION="v$TARGET_VERSION" ;;
    esac
    BASE_URL="https://github.com/$REPO/releases/download/$TARGET_VERSION"
fi

TMP_DIR="$(mktemp -d -t jx-install-XXXXXXXX)"
trap 'rm -rf "$TMP_DIR"' EXIT INT TERM

echo "=> Fetching checksum manifest from $BASE_URL/SHA256SUMS..."
if ! curl -sSfL "$BASE_URL/SHA256SUMS" -o "$TMP_DIR/SHA256SUMS"; then
    echo "Error: failed to download SHA256SUMS from $BASE_URL." >&2
    echo "Please check your network connection or verify that release '$TARGET_VERSION' exists." >&2
    exit 1
fi

# Extract archive name and expected hash
ARCHIVE_ENTRY="$(grep 'linux-x86_64-musl\.tar\.gz$' "$TMP_DIR/SHA256SUMS" | head -n 1)"
if [ -z "$ARCHIVE_ENTRY" ]; then
    echo "Error: no matching linux-x86_64-musl tar.gz archive in SHA256SUMS." >&2
    exit 1
fi

EXPECTED_HASH="$(echo "$ARCHIVE_ENTRY" | awk '{print $1}')"
ARCHIVE_NAME="$(echo "$ARCHIVE_ENTRY" | awk '{print $2}' | tr -d '\r')"

echo "=> Downloading $ARCHIVE_NAME..."
if ! curl -sSfL "$BASE_URL/$ARCHIVE_NAME" -o "$TMP_DIR/$ARCHIVE_NAME"; then
    echo "Error: failed to download $BASE_URL/$ARCHIVE_NAME." >&2
    exit 1
fi

echo "=> Verifying SHA256 checksum..."
ACTUAL_HASH="$(cd "$TMP_DIR" && $HASH_CMD "$ARCHIVE_NAME" | awk '{print $1}')"
if [ "$ACTUAL_HASH" != "$EXPECTED_HASH" ]; then
    echo "Error: SHA256 checksum mismatch for $ARCHIVE_NAME." >&2
    echo "  Expected: $EXPECTED_HASH" >&2
    echo "  Actual:   $ACTUAL_HASH" >&2
    exit 1
fi
echo "✓ Checksum verified ($ACTUAL_HASH)"

echo "=> Extracting $ARCHIVE_NAME..."
tar -xzf "$TMP_DIR/$ARCHIVE_NAME" -C "$TMP_DIR"

if [ ! -f "$TMP_DIR/jx" ]; then
    echo "Error: extracted archive does not contain 'jx' binary." >&2
    exit 1
fi

chmod 755 "$TMP_DIR/jx"

# Pre-execution sanity check
DETECTED_VER="$("$TMP_DIR/jx" --version 2>/dev/null || true)"
if [ -z "$DETECTED_VER" ]; then
    echo "Error: downloaded binary failed self-test." >&2
    exit 1
fi

# Install
mkdir -p "$INSTALL_DIR"
TARGET_BIN="$INSTALL_DIR/jx"
TEMP_TARGET="$INSTALL_DIR/.jx.install.$$"

cp "$TMP_DIR/jx" "$TEMP_TARGET"
chmod 755 "$TEMP_TARGET"
mv -f "$TEMP_TARGET" "$TARGET_BIN"

# Older pinned releases do not include the language server.
if [ -L "$TMP_DIR/jx-lsp" ] && [ "$(readlink "$TMP_DIR/jx-lsp")" = jx ]; then
    LSP="$INSTALL_DIR/jx-lsp"
    if ln -sT jx "$LSP" 2>/dev/null || [ "$(readlink "$LSP" 2>/dev/null || :)" = jx ]; then
        echo "Language server installed to $LSP"
    else
        echo "Notice: skipping '$LSP'. Use 'jx lsp' instead." >&2
    fi
fi

echo ""
echo "=========================================================="
echo "  ✓ $DETECTED_VER installed successfully to $TARGET_BIN"
echo "=========================================================="
echo ""

# PATH check
case ":$PATH:" in
    *":$INSTALL_DIR:"*) ;;
    *)
        echo "Notice: '$INSTALL_DIR' is not in your current PATH."
        echo "To run 'jx' from anywhere, add it to your shell configuration:"
        echo ""
        echo "  export PATH=\"$INSTALL_DIR:\$PATH\""
        echo ""
        echo "For bash: echo 'export PATH=\"$INSTALL_DIR:\$PATH\"' >> ~/.bashrc"
        echo "For zsh:  echo 'export PATH=\"$INSTALL_DIR:\$PATH\"' >> ~/.zshrc"
        echo ""
        ;;
esac

# Install a per-user Bash completion without disturbing an existing file on failure.
COMPLETION_DIR="${XDG_DATA_HOME:-$HOME/.local/share}/bash-completion/completions"
COMPLETION_TMP=""
if mkdir -p "$COMPLETION_DIR" 2>/dev/null &&
    COMPLETION_TMP="$(mktemp "$COMPLETION_DIR/.jx.XXXXXXXX" 2>/dev/null)" &&
    "$TARGET_BIN" completions bash 2>/dev/null >"$COMPLETION_TMP" &&
    [ -s "$COMPLETION_TMP" ] &&
    mv -fT "$COMPLETION_TMP" "$COMPLETION_DIR/jx" 2>/dev/null; then
    echo "Bash completion installed to $COMPLETION_DIR/jx"
else
    if [ -n "$COMPLETION_TMP" ]; then
        rm -f "$COMPLETION_TMP" 2>/dev/null || :
    fi
    echo "Notice: skipping Bash completion installation." >&2
fi

echo "To enable completion in the current Bash session (with jx on PATH):"
echo '  source <(jx completions bash)'
echo ""

echo "Quick start:"
echo "  jx --help           # Show CLI options"
echo "  jx repl             # Start interactive REPL"
echo "  jx update --check   # Check for future updates"
echo ""
