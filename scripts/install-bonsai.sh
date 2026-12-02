#!/bin/bash
# Keep the verified weights and native runtime outside the app bundle and profile backups.
set -euo pipefail
export PATH=/usr/bin:/bin:/usr/sbin:/sbin
umask 077

die() { printf '%s\n' "$*" >&2; exit 1; }

[[ "$(uname -sm)" == "Darwin arm64" ]] || die "Takt Bonsai requires macOS on Apple Silicon."
[[ $# -le 2 ]] || die "Usage: $0 [9b|9b-ptq1_0] [install-dir]"
install_dir="${2:-$HOME/Library/Application Support/dev.takt.desktop/bonsai}"
release=prism-b12220-41c86f7
archive="llama-${release}-bin-macos-arm64.tar.gz"
archive_digest=0281adb71a1d4000181aa3e9a0acbfec4189b1dc67dfb8091847b1c42aa0b10d
repo=prism-ml/Ternary-Bonsai-2-9B-gguf
revision=82265ccc78ddaac4700286a35e9badcc32376dd9
case "${1:-9b}" in
  9b)
    model=Ternary-Bonsai-2-9B-PQ2_0-MTP-Q8_0.gguf
    digest=c79fcdfaf6b7bf47089b50dadcfd11f9ce7d3e96adf3bbefde7912e5ef69e22b
    ;;
  9b-ptq1_0)
    model=Ternary-Bonsai-2-9B-PTQ1_0.gguf
    digest=3561df7ac7d26a71ffa991ac2db740b10841c3a350aa2676ccd3ff5d428b4e8b
    ;;
  *) die "Usage: $0 [9b|9b-ptq1_0] [install-dir]" ;;
esac

mkdir -p -- "$install_dir"
[[ ! -L "${install_dir%/}" ]] || die "Install directory must not be a symbolic link."
cd -P -- "$install_dir"
mode=$(stat -f %Lp .)
[[ -O . ]] && (( (8#$mode & 022) == 0 )) || die "Install directory must be owned by you and writable only by you."

# Reject links before writing a lock, a partial download, or mutable file attributes.
private_file() {
  [[ ! -L "$1" && ( ! -e "$1" || ( -f "$1" && -O "$1" && $(stat -f %l "$1") == 1 ) ) ]] ||
    die "Unsafe file in install directory: $1"
}

private_file .install.lock
exec 9>>.install.lock
# BSD flock is shared with the parent shell through its inherited open file description.
# System Perl also works on macOS releases without lockf's file-descriptor syntax.
perl -MFcntl=:flock -e 'flock(STDIN, LOCK_EX) or die "Cannot lock installer: $!\n"' <&9

verified() {
  [[ -f "$1" ]] && shasum -a 256 -c -s <<< "$2  $1"
}

download() {
  local url="$1" file="$2" hash="$3" part="$2.part" resumed status code
  # Final cache entries are read or atomically replaced, so verified hard links are safe.
  [[ ! -L "$file" && ( ! -e "$file" || -f "$file" ) ]] || die "Unsafe cache entry: $file"
  private_file "$part"
  if verified "$file" "$hash"; then
    return
  fi

  # A complete partial can be promoted after interruption between verification and rename.
  if verified "$part" "$hash"; then
    mv -f "$part" "$file"
    return
  fi
  while :; do
    resumed=false
    if [[ -s "$part" ]]; then resumed=true; fi
    if status=$(curl -q --proto '=https' --proto-redir '=https' --fail --location --retry 3 \
        --connect-timeout 20 --continue-at - --silent --show-error --output "$part" \
        --write-out '%{http_code}' "$url"); then
      if verified "$part" "$hash"; then
        mv -f "$part" "$file"
        return
      fi
      rm -f "$part"
      [[ "$resumed" == true ]] || die "SHA-256 mismatch for $file."
    else
      code=$?
      # Range errors require a fresh download. Preserve progress on ordinary network errors.
      if [[ "$resumed" == true && ( "$code" == 33 || "$code" == 36 || "$status" == 416 ) ]]; then
        rm -f "$part"
      else
        return "$code"
      fi
    fi
  done
}

printf 'Installing %s with PrismML’s fork of llama.cpp in %s. Takt removes macOS quarantine from verified executables and dylibs.\n' "$model" "$PWD" >&2
download "https://github.com/PrismML-Eng/llama.cpp/releases/download/$release/$archive" "$archive" "$archive_digest"
stage=$(mktemp -d .runtime.XXXXXXXX)
trap 'rm -rf -- "$stage"' EXIT
trap 'exit 130' INT
trap 'exit 143' TERM
tar -xzf "$archive" --strip-components=1 -C "$stage"
[[ -x "$stage/llama-server" ]] || die "The verified archive is missing llama-server."

runtime="$stage"
if [[ -e "$release" || -L "$release" ]]; then
  [[ -d "$release" && ! -L "$release" && -O "$release" ]] || die "Unsafe runtime directory: $release"
  mode=$(stat -f %Lp "$release")
  (( (8#$mode & 022) == 0 )) || die "Runtime directory must be writable only by you."
  runtime="$release"
fi

# Check the whole official executable/library set before clearing the first attribute.
entries=()
for ref in "$stage"/*; do
  [[ -x "$ref" || "$ref" == *.dylib ]] || continue
  name=${ref##*/}
  item="$runtime/$name"
  if [[ -L "$ref" ]]; then
    target=$(readlink "$ref")
    [[ "$target" != */* && -f "$ref" && -L "$item" && "$(readlink "$item")" == "$target" ]] ||
      die "Runtime link does not match the official archive: $name"
  else
    private_file "$item"
    [[ -f "$item" && -x "$item" ]] || die "Runtime file missing or not executable: $name"
    mode=$(stat -f %Lp "$item")
    (( (8#$mode & 022) == 0 )) || die "Runtime file must be writable only by you: $name"
    if [[ "$runtime" != "$stage" ]]; then
      cmp -s "$ref" "$item" || die "Runtime file does not match the official archive: $name"
    fi
  fi
  entries+=("$item")
done

download "https://huggingface.co/$repo/resolve/$revision/$model" "$model" "$digest"
for item in "${entries[@]}"; do
  # Operate on a verified symlink itself. Its regular target is independently verified.
  attrs=$(xattr -s "$item")
  if [[ $'\n'$attrs$'\n' == *$'\ncom.apple.quarantine\n'* ]]; then
    xattr -s -d com.apple.quarantine "$item"
  fi
done
if [[ "$runtime" == "$stage" ]]; then
  mv "$stage" "$release"
fi
printf 'Bonsai installed in %s\n' "$PWD"
