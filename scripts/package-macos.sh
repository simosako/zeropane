#!/usr/bin/env bash
set -euo pipefail

# Build and package zeropane.app and a compressed macOS .dmg installer.
#
# Usage:
#   ./scripts/package-macos.sh [--arch universal|arm64|x86_64]
#                              [--out-dir dist]
#                              [--version X.Y.Z]
#                              [--binary /path/to/zeropane]
#                              [--skip-dmg]

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
REPO_ROOT="$(cd "${SCRIPT_DIR}/.." && pwd)"

APP_NAME="zeropane"
BUNDLE_ID="dev.zeropane.app"
COPYRIGHT="© 2026 Akira Shimosako"
MIN_MACOS_VERSION="13.0"

ARCH="universal"
OUT_DIR="${REPO_ROOT}/dist"
VERSION=""
BINARY_OVERRIDE=""
SKIP_DMG=0

usage() {
  cat <<'EOF'
Usage: scripts/package-macos.sh [options]

Options:
  --arch <universal|arm64|x86_64>  Target architecture (default: universal)
  --out-dir <dir>                  Output directory (default: dist)
  --version <semver>               Override version (default: parsed from Cargo.toml)
  --binary <path>                  Use an existing compiled binary instead of building
  --skip-dmg                       Build only zeropane.app without creating a .dmg
  -h, --help                       Show this help message
EOF
}

while [[ $# -gt 0 ]]; do
  case "$1" in
    --arch)
      ARCH="${2:?--arch requires a value}"
      shift 2
      ;;
    --out-dir)
      OUT_DIR="${2:?--out-dir requires a value}"
      shift 2
      ;;
    --version)
      VERSION="${2:?--version requires a value}"
      shift 2
      ;;
    --binary)
      BINARY_OVERRIDE="${2:?--binary requires a value}"
      shift 2
      ;;
    --skip-dmg)
      SKIP_DMG=1
      shift
      ;;
    -h|--help)
      usage
      exit 0
      ;;
    *)
      echo "Unknown option: $1" >&2
      usage >&2
      exit 1
      ;;
  esac
done

case "${ARCH}" in
  universal|arm64|x86_64) ;;
  *)
    echo "Unsupported --arch '${ARCH}' (expected universal, arm64, or x86_64)" >&2
    exit 1
    ;;
esac

if [[ -z "${VERSION}" ]]; then
  VERSION="$(python3 - "${REPO_ROOT}/Cargo.toml" <<'PY'
import re, sys
text = open(sys.argv[1], encoding="utf-8").read()
in_pkg = False
for line in text.splitlines():
    s = line.strip()
    if s.startswith("["):
        in_pkg = (s == "[package]")
        continue
    if in_pkg:
        m = re.match(r'^version\s*=\s*"([^"]+)"', s)
        if m:
            print(m.group(1))
            sys.exit(0)
sys.exit("Could not find [package] version in Cargo.toml")
PY
)"
fi

ICON_SRC="${REPO_ROOT}/assets/AppIcon.icns"
if [[ ! -f "${ICON_SRC}" ]]; then
  echo "Missing ${ICON_SRC}. Run 'python3 scripts/generate-icon.py' first." >&2
  exit 1
fi

require_target() {
  local triple="$1"
  if command -v rustup >/dev/null 2>&1; then
    if ! rustup target list --installed | grep -qx "${triple}"; then
      echo "Rust target '${triple}' is not installed. Run: rustup target add ${triple}" >&2
      exit 1
    fi
  fi
}

mkdir -p "${OUT_DIR}"
APP_BUNDLE="${OUT_DIR}/${APP_NAME}.app"
rm -rf "${APP_BUNDLE}"
mkdir -p "${APP_BUNDLE}/Contents/MacOS" "${APP_BUNDLE}/Contents/Resources"

EXECUTABLE="${APP_BUNDLE}/Contents/MacOS/${APP_NAME}"

if [[ -n "${BINARY_OVERRIDE}" ]]; then
  if [[ ! -f "${BINARY_OVERRIDE}" ]]; then
    echo "Specified --binary does not exist: ${BINARY_OVERRIDE}" >&2
    exit 1
  fi
  cp "${BINARY_OVERRIDE}" "${EXECUTABLE}"
else
  cd "${REPO_ROOT}"
  case "${ARCH}" in
    universal)
      require_target "aarch64-apple-darwin"
      require_target "x86_64-apple-darwin"
      echo "==> Building release binary for aarch64-apple-darwin..."
      cargo build --release --locked --target aarch64-apple-darwin
      echo "==> Building release binary for x86_64-apple-darwin..."
      cargo build --release --locked --target x86_64-apple-darwin
      echo "==> Merging Universal Mach-O binary with lipo..."
      lipo -create \
        -output "${EXECUTABLE}" \
        "${REPO_ROOT}/target/aarch64-apple-darwin/release/${APP_NAME}" \
        "${REPO_ROOT}/target/x86_64-apple-darwin/release/${APP_NAME}"
      ;;
    arm64)
      require_target "aarch64-apple-darwin"
      echo "==> Building release binary for aarch64-apple-darwin..."
      cargo build --release --locked --target aarch64-apple-darwin
      cp "${REPO_ROOT}/target/aarch64-apple-darwin/release/${APP_NAME}" "${EXECUTABLE}"
      ;;
    x86_64)
      require_target "x86_64-apple-darwin"
      echo "==> Building release binary for x86_64-apple-darwin..."
      cargo build --release --locked --target x86_64-apple-darwin
      cp "${REPO_ROOT}/target/x86_64-apple-darwin/release/${APP_NAME}" "${EXECUTABLE}"
      ;;
  esac
fi

chmod +x "${EXECUTABLE}"
cp "${ICON_SRC}" "${APP_BUNDLE}/Contents/Resources/AppIcon.icns"

PLIST_PATH="${APP_BUNDLE}/Contents/Info.plist"
cat > "${PLIST_PATH}" <<EOF
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
  <key>CFBundleDevelopmentRegion</key>
  <string>en</string>
  <key>CFBundleDisplayName</key>
  <string>${APP_NAME}</string>
  <key>CFBundleExecutable</key>
  <string>${APP_NAME}</string>
  <key>CFBundleIconFile</key>
  <string>AppIcon</string>
  <key>CFBundleIdentifier</key>
  <string>${BUNDLE_ID}</string>
  <key>CFBundleInfoDictionaryVersion</key>
  <string>6.0</string>
  <key>CFBundleName</key>
  <string>${APP_NAME}</string>
  <key>CFBundlePackageType</key>
  <string>APPL</string>
  <key>CFBundleShortVersionString</key>
  <string>${VERSION}</string>
  <key>CFBundleVersion</key>
  <string>${VERSION}</string>
  <key>LSApplicationCategoryType</key>
  <string>public.app-category.utilities</string>
  <key>LSMinimumSystemVersion</key>
  <string>${MIN_MACOS_VERSION}</string>
  <key>NSHighResolutionCapable</key>
  <true/>
  <key>NSHumanReadableCopyright</key>
  <string>${COPYRIGHT}</string>
</dict>
</plist>
EOF

plutil -lint "${PLIST_PATH}"
echo "==> Ad-hoc signing ${APP_BUNDLE}..."
codesign --force --deep --sign - "${APP_BUNDLE}"
codesign --verify --deep --strict "${APP_BUNDLE}"

echo "==> Binary architecture summary:"
lipo -info "${EXECUTABLE}"

if [[ "${SKIP_DMG}" -eq 1 ]]; then
  echo "==> Done (--skip-dmg): ${APP_BUNDLE}"
  exit 0
fi

DMG_NAME="${APP_NAME}-${VERSION}-macos-${ARCH}.dmg"
DMG_PATH="${OUT_DIR}/${DMG_NAME}"
SHA_PATH="${DMG_PATH}.sha256"
rm -f "${DMG_PATH}" "${SHA_PATH}"

STAGE_DIR="$(mktemp -d "${TMPDIR:-/tmp}/zeropane-dmg-stage.XXXXXX")"
trap 'rm -rf "${STAGE_DIR}"' EXIT

cp -R "${APP_BUNDLE}" "${STAGE_DIR}/${APP_NAME}.app"
ln -s /Applications "${STAGE_DIR}/Applications"

echo "==> Creating compressed DMG ${DMG_PATH}..."
hdiutil create \
  -volname "${APP_NAME}" \
  -srcfolder "${STAGE_DIR}" \
  -ov \
  -format UDZO \
  "${DMG_PATH}" >/dev/null

(
  cd "${OUT_DIR}"
  shasum -a 256 "${DMG_NAME}" > "${DMG_NAME}.sha256"
)

echo "==> Packaged artifacts:"
ls -lh "${DMG_PATH}" "${SHA_PATH}"
cat "${SHA_PATH}"
