#!/usr/bin/env bash
# Rebuild the lists of DLLs and API sets that the full OS of the oldest supported
# Windows releases provides: Windows 10 build 10240 and Windows Server 2016 build 14393.
#
# Usage: reproduce.sh <workdir> [release ...]
#
# Each release is 10240 or 14393. With no release, the script does both. For each
# release it downloads the ISO into <workdir>/dl, checks its size and SHA-256,
# unpacks sources/install.wim, and writes to <workdir>/out:
#   <list>-x64-dlls.txt               lower-case names that every image in install.wim has
#   <list>-apisets.tsv                every API set schema entry of each image and whether it resolves
#   <list>-image-differences.tsv      the names that only some images have
#   <list>-summary.txt                links, sizes, hashes, image values, and counts
#
# Needs: bash 4.4 or later, curl, 7z, sha256sum, and Python 3.10 or later (stdlib only).
set -euo pipefail
shopt -s inherit_errexit

work="${1:?usage: reproduce.sh <workdir> [release ...]}"
shift
releases=("$@")
[ "${#releases[@]}" -gt 0 ] || releases=(10240 14393)
here="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
helper="$here/full_os_dlls.py"

die() { echo "$*" >&2; exit 1; }

source_for() {
  # Prints: list name, link, file size in bytes, SHA-256.
  case "$1" in
    10240) echo "windows-10-ltsb-2015-eval-10240.16384" \
      "https://download.microsoft.com/download/6/2/4/624ECF83-38A6-4D64-8758-FABC099503DC/10240.16384.150709-1700.TH1_CLIENTENTERPRISE_S_EVAL_X64FRE_EN-US.ISO" \
      3696842752 94695bc18179d9f9111b36805111594b7537c965d45f72b319485e95d438f571 ;;
    14393) echo "windows-server-2016-eval-14393-refresh" \
      "https://go.microsoft.com/fwlink/p/?LinkID=2195174" \
      6972221440 1ce702a578a3cb1ac3d14873980838590f06d5b7101c5daaccbac9d73f1fb50f ;;
  esac
}

for release in "${releases[@]}"; do
  case "$release" in
    10240 | 14393) ;;
    *) die "unknown release $release, expected 10240 or 14393" ;;
  esac
done

mkdir -p "$work/dl" "$work/out"
for release in "${releases[@]}"; do
  read -r list url size expected <<<"$(source_for "$release")"
  iso="$work/dl/$release.iso"
  effective_file="$work/dl/$release.url"
  headers="$work/dl/$release.headers"
  actual=""
  if [ -f "$iso" ] && [ -f "$effective_file" ] && [ -f "$headers" ]; then
    actual="$(sha256sum "$iso" | cut -d' ' -f1)"
  fi
  if [ "$actual" != "$expected" ]; then
    rm -f "$iso" "$effective_file" "$headers"
    curl -fL --retry 4 --retry-delay 2 -sS -D "$headers.part" -o "$iso.part" -w '%{url_effective}' "$url" > "$effective_file.part"
    mv "$iso.part" "$iso"
    mv "$effective_file.part" "$effective_file"
    mv "$headers.part" "$headers"
    actual="$(sha256sum "$iso" | cut -d' ' -f1)"
  fi
  actual_size="$(stat -c %s "$iso")"
  [ "$actual_size" -eq "$size" ] || die "$release ISO is $actual_size bytes, expected $size"
  [ "$actual" = "$expected" ] || die "$release ISO SHA-256 mismatch: got $actual, expected $expected"
  # The header file holds every response of the redirect chain. The last one carried the ISO.
  etag="$(tr -d '\r' < "$headers" | awk 'tolower($1) == "etag:" { v = $2 } END { print v }')"
  modified="$(tr -d '\r' < "$headers" | awk 'tolower($1) == "last-modified:" { $1 = ""; v = substr($0, 2) } END { print v }')"

  wim_dir="$work/wim/$release"
  rm -rf "$wim_dir"
  mkdir -p "$wim_dir"
  7z x -y -o"$wim_dir" "$iso" sources/install.wim >/dev/null
  wim="$wim_dir/sources/install.wim"
  [ -f "$wim" ] || die "$release ISO has no sources/install.wim"

  listing="$wim_dir/listing.txt"
  7z l -slt "$wim" > "$listing"
  mapfile -t schemas < <(python3 -I "$helper" schema-paths "$wim" "$listing")
  [ "${#schemas[@]}" -gt 0 ] || die "$release install.wim: no apisetschema.dll found"
  7z x -y -o"$wim_dir/files" "$wim" "${schemas[@]}" >/dev/null

  python3 -I "$helper" build "$wim" "$listing" "$wim_dir/files" "$work/out" "$list" \
    "link=$url" \
    "url=$(cat "$effective_file")" \
    "file_name=$(sed 's|.*/||' "$effective_file")" \
    "file_size=$actual_size" \
    "file_sha256=$actual" \
    "etag=$etag" \
    "last_modified=$modified" \
    "install_wim_size=$(stat -c %s "$wim")" \
    "install_wim_sha256=$(sha256sum "$wim" | cut -d' ' -f1)" \
    "7zip_version=$(7z | sed -n 2p | cut -d' ' -f2)" \
    "python_version=$(python3 -c 'import platform; print(platform.python_version())')"

  cat "$work/out/$list-summary.txt"
done
echo "Outputs in $work/out"
