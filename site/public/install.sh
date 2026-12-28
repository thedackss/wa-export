#!/bin/sh
# Installs or updates wa-export on Linux, only for your user:
#   curl -fsSL https://wa.zar.software/install.sh | sh
# It downloads the latest release, checks it and puts it in ~/.local/bin.
# To uninstall: rm ~/.local/bin/wa-export
set -eu

fail() {
  echo "wa-export: $1" >&2
  exit 1
}

download() {
  if command -v curl >/dev/null 2>&1; then
    curl -fL --retry 3 "$3" -o "$2" -- "$1"
  else
    wget -q -O "$2" "$1"
  fi
}

# Asks which version is the latest once, so all the files come from the same one: right after
# a release, GitHub can send each "latest" link to a different version for some minutes
find_downloads() {
  releases=https://github.com/thedackss/wa-export/releases
  api=https://api.github.com/repos/thedackss/wa-export/releases/latest
  if command -v curl >/dev/null 2>&1; then answer=$(curl -fsSL "$api" 2>/dev/null || true); else answer=$(wget -qO- "$api" 2>/dev/null || true); fi
  tag=$(printf '%s\n' "$answer" | sed -n 's/.*"tag_name": *"\([^"]*\)".*/\1/p' | head -n 1)
  if [ -n "$tag" ]; then echo "$releases/download/$tag"; else echo "$releases/latest/download"; fi
}

# Everything is in a function so that nothing runs if the script arrives cut off
main() {
  file=wa-export-linux
  folder="${WA_EXPORT_BIN:-$HOME/.local/bin}"

  [ "$(uname -s)" = Linux ] || fail "this installer is for Linux. Other options: https://github.com/thedackss/wa-export"
  case "$(uname -m)" in
    x86_64 | amd64) ;;
    *) fail "there is no download for $(uname -m) yet. You can build it: https://github.com/thedackss/wa-export" ;;
  esac
  command -v curl >/dev/null 2>&1 || command -v wget >/dev/null 2>&1 || fail "curl or wget is needed"
  command -v sha256sum >/dev/null 2>&1 || fail "sha256sum is needed"

  base="${WA_EXPORT_DOWNLOADS:-$(find_downloads)}"
  mkdir -p "$folder"
  # In the same folder, so the last step replaces the program at once
  temp=$(mktemp -d "$folder/.wa-export.XXXXXX")
  trap 'rm -rf "${temp:?}"' EXIT
  trap 'exit 1' INT TERM

  echo "Downloading wa-export"
  download "$base/$file" "$temp/$file" --progress-bar || fail "the download failed"
  download "$base/SHA256SUMS" "$temp/SHA256SUMS" --silent || fail "the download failed"
  expected=$(awk -v file="$file" '$2 == file || $2 == "*" file { print $1 }' "$temp/SHA256SUMS")
  actual=$(sha256sum "$temp/$file" | cut -d ' ' -f 1)
  [ -n "$expected" ] && [ "$expected" = "$actual" ] || fail "the download is not the published file. Try again"

  chmod 755 "$temp/$file"
  version=$("$temp/$file" --version 2>/dev/null) || fail "it does not run on this system: it needs glibc 2.31 or newer (Ubuntu 20.04, Debian 11, Fedora 32)"
  mv -f "$temp/$file" "$folder/wa-export"

  echo "Installed $version in $folder"
  case ":$PATH:" in
    *":$folder:"*) echo "Open it with: wa-export" ;;
    *)
      echo "Open it with: $folder/wa-export"
      echo "To open it as just wa-export, add this line to your ~/.bashrc or ~/.zshrc and open a new terminal:"
      echo "  export PATH=\"$folder:\$PATH\""
      ;;
  esac
}

main
