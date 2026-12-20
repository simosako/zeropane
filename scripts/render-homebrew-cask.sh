#!/usr/bin/env bash
set -euo pipefail

# Render the Homebrew Cask definition (Casks/zeropane.rb) for a zeropane release.
#
# Usage:
#   ./scripts/render-homebrew-cask.sh --version <X.Y.Z> \
#                                     --sha256-arm64 <64-hex> \
#                                     --sha256-x86_64 <64-hex> \
#                                     [--output <path>]

VERSION=""
SHA256_ARM64=""
SHA256_X86_64=""
OUTPUT=""

usage() {
  cat <<'EOF'
Usage: scripts/render-homebrew-cask.sh --version <X.Y.Z> --sha256-arm64 <64-hex> --sha256-x86_64 <64-hex> [--output <path>]

Options:
  --version <semver>         Release version without leading 'v' (e.g. 0.4.0)
  --sha256-arm64 <64-hex>    SHA-256 checksum of zeropane-<version>-macos-arm64.dmg
  --sha256-x86_64 <64-hex>   SHA-256 checksum of zeropane-<version>-macos-x86_64.dmg
  --output <path>            Destination file path (default: stdout)
  -h, --help                 Show this help message
EOF
}

validate_sha256() {
  local flag="$1"
  local value="$2"
  if [[ -z "${value}" ]]; then
    echo "Error: ${flag} is required" >&2
    usage >&2
    exit 1
  fi
  value="$(printf '%s' "${value}" | tr '[:upper:]' '[:lower:]')"
  if [[ ! "${value}" =~ ^[0-9a-f]{64}$ ]]; then
    echo "Error: invalid ${flag} '${value}' (expected 64 hexadecimal characters)" >&2
    exit 1
  fi
  printf '%s' "${value}"
}

while [[ $# -gt 0 ]]; do
  case "$1" in
    --version)
      VERSION="${2:?--version requires a value}"
      shift 2
      ;;
    --sha256-arm64)
      SHA256_ARM64="${2:?--sha256-arm64 requires a value}"
      shift 2
      ;;
    --sha256-x86_64)
      SHA256_X86_64="${2:?--sha256-x86_64 requires a value}"
      shift 2
      ;;
    --output)
      OUTPUT="${2:?--output requires a value}"
      shift 2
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

if [[ -z "${VERSION}" ]]; then
  echo "Error: --version is required" >&2
  usage >&2
  exit 1
fi

if [[ ! "${VERSION}" =~ ^[0-9]+\.[0-9]+\.[0-9]+([-.][0-9A-Za-z.+_-]+)?$ ]]; then
  echo "Error: invalid --version '${VERSION}' (expected semver without leading 'v', e.g. 0.4.0)" >&2
  exit 1
fi

SHA256_ARM64="$(validate_sha256 --sha256-arm64 "${SHA256_ARM64}")"
SHA256_X86_64="$(validate_sha256 --sha256-x86_64 "${SHA256_X86_64}")"

render_cask() {
  cat <<EOF
cask "zeropane" do
  arch arm: "arm64", intel: "x86_64"

  version "${VERSION}"
  sha256 arm:   "${SHA256_ARM64}",
         intel: "${SHA256_X86_64}"

  url "https://github.com/simosako/zeropane/releases/download/v#{version}/zeropane-#{version}-macos-#{arch}.dmg"
  name "zeropane"
  desc "Lightweight, native macOS dual-pane file manager"
  homepage "https://github.com/simosako/zeropane"

  depends_on macos: :ventura

  app "zeropane.app"

  postflight_steps do
    run "/usr/bin/xattr",
        args: ["-dr", "com.apple.quarantine", "{{appdir}}/zeropane.app"]
  end

  zap trash: [
    "~/Library/Application Support/zeropane",
  ]
end
EOF
}

if [[ -z "${OUTPUT}" ]]; then
  render_cask
else
  mkdir -p "$(dirname "${OUTPUT}")"
  TMP_FILE="$(mktemp "${OUTPUT}.tmp.XXXXXX")"
  trap 'rm -f "${TMP_FILE}"' EXIT
  render_cask > "${TMP_FILE}"
  mv "${TMP_FILE}" "${OUTPUT}"
  trap - EXIT
fi
