#!/usr/bin/env bash
# Search the INF files of Windows images for virtio device IDs (PCI\VEN_1AF4) and
# for the class-code IDs of the lab's virtio disk and network device.
#
# Usage: reproduce.sh <workdir> [source ...]
#
# Each source is server2025, win11-24h2, win10-22h2, or winpe. With no source, the
# script does all four, one at a time. For each source it downloads the file into
# <workdir>/dl and checks its size and hash, unpacks the WIM files, and unpacks only
# the .inf files of the chosen images into <workdir>/inf/<page>. It stops when 7-Zip
# unpacks a different set of .inf files for an image than it listed. It writes to
# <workdir>/out:
#   <page>-virtio.tsv     every INF that names a PCI\VEN_1AF4 ID or a virtio class-code
#                         ID, and wider matches
#   <page>-summary.txt    links, sizes, hashes, image values, and counts
# <page> is the name of the research page the result goes on.
#
# The ISO and the WIM files unpacked from it take about 12 GB at once, and an ESD
# about 5 GB. The script deletes them when a source is done, unless KEEP_DOWNLOADS=1
# is set. The winpe source runs tools/re/winpe/reproduce.sh in <workdir>/winpe and
# keeps what that script writes.
#
# Needs: bash 4.4 or later, curl, 7z, sha1sum, sha256sum, and Python 3.10 or later
# (stdlib only). The winpe source also needs msiinfo from msitools.
set -euo pipefail
shopt -s inherit_errexit

work="${1:?usage: reproduce.sh <workdir> [source ...]}"
shift
sources=("$@")
[ "${#sources[@]}" -gt 0 ] || sources=(server2025 win11-24h2 win10-22h2 winpe)
here="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
helper="$here/virtio_inf.py"

py() { python3 -I "$helper" "$@"; }
die() { echo "$*" >&2; exit 1; }

for source in "${sources[@]}"; do
  case "$source" in
    server2025 | win11-24h2 | win10-22h2 | winpe) ;;
    *) die "unknown source $source, expected server2025, win11-24h2, win10-22h2, or winpe" ;;
  esac
done

# Download $2 to $1 unless $1 is there with the SHA-256 $3. Write the final URL to
# $1.url and the response headers to $1.headers.
download() {
  local dest="$1" url="$2" want="${3:-}"
  if [ -n "$want" ] && [ -f "$dest" ] && [ -f "$dest.url" ] && [ -f "$dest.headers" ] \
    && [ "$(sha256sum "$dest" | cut -d' ' -f1)" = "$want" ]; then
    return
  fi
  rm -f "$dest" "$dest.url" "$dest.headers"
  curl -fL --retry 4 --retry-delay 2 -sS -D "$dest.headers.part" -o "$dest.part" -w '%{url_effective}' "$url" > "$dest.url.part"
  mv "$dest.part" "$dest"
  mv "$dest.url.part" "$dest.url"
  mv "$dest.headers.part" "$dest.headers"
}

# The header file holds every response of the redirect chain. The last one carried the file.
header() {
  tr -d '\r' < "$1" | awk -v h="$2:" 'tolower($1) == h { $1 = ""; v = substr($0, 2) } END { print v }'
}

# Unpack the .inf files of each chosen image of WIM $3 into <workdir>/inf/$1/$2-<index>,
# and scan them. The rest of the arguments are <edition>/<installation-type> pairs.
scan_wim() {
  local page="$1" label="$2" wim="$3"
  shift 3
  local listing="$wim.listing" index dir
  {
    echo "${label}_size: $(stat -c %s "$wim")"
    echo "${label}_sha256: $(sha256sum "$wim" | cut -d' ' -f1)"
    py images "$wim" | while IFS=$'\t' read -r i edition kind version arch name; do
      echo "${label}_image_${i}: $edition | $kind | $version | ARCH $arch | $name"
    done
  } >> "$work/out/$page-summary.txt"
  7z l -slt "$wim" > "$listing"
  for index in $(py select "$wim" "$@"); do
    dir="$work/inf/$page/$label-$index"
    rm -rf "$dir"
    mkdir -p "$dir"
    py inf-paths "$listing" "$index" > "$dir.list"
    [ -s "$dir.list" ] || die "$label image $index holds no .inf file"
    7z x -y -spd -scsUTF-8 -o"$dir" "$wim" @"$dir.list" >/dev/null
    py check-unpacked "$dir.list" "$dir" "$label" "$index"
    py scan "$dir" "$work/out" "$page" "$label" "$index"
  done
}

start_summary() {
  local page="$1"
  rm -f "$work/out/$page-summary.txt" "$work/out/$page-virtio.tsv"
  rm -rf "$work/inf/$page"
  {
    echo "date: $(date -u +%Y-%m-%d)"
    echo "7zip_version: $(7z | sed -n 2p | cut -d' ' -f2)"
    echo "python_version: $(python3 -c 'import platform; print(platform.python_version())')"
  } > "$work/out/$page-summary.txt"
}

file_facts() {
  local page="$1" link="$2" file="$3"
  {
    echo "link: $link"
    echo "url: $(cat "$file.url")"
    echo "file_name: $(sed 's|.*/||' "$file.url")"
    echo "file_size: $(stat -c %s "$file")"
    echo "file_sha256: $(sha256sum "$file" | cut -d' ' -f1)"
    echo "etag: $(header "$file.headers" etag)"
    echo "last_modified: $(header "$file.headers" last-modified)"
  } >> "$work/out/$page-summary.txt"
}

do_iso() {
  local page="windows-server-2025-eval-26100.1742"
  local link="https://go.microsoft.com/fwlink/?linkid=2293312"
  local size=6014152704 sha256=d0ef4502e350e3c6c53c15b1b3020d38a5ded011bf04998e950720ac8579b23d
  local iso="$work/dl/server2025.iso" wims="$work/wim/server2025"
  start_summary "$page"
  download "$iso" "$link" "$sha256"
  [ "$(stat -c %s "$iso")" -eq "$size" ] || die "server2025 ISO is $(stat -c %s "$iso") bytes, expected $size"
  [ "$(sha256sum "$iso" | cut -d' ' -f1)" = "$sha256" ] || die "server2025 ISO SHA-256 mismatch"
  file_facts "$page" "$link" "$iso"
  rm -rf "$wims"
  mkdir -p "$wims"
  7z x -y -o"$wims" "$iso" sources/boot.wim sources/install.wim >/dev/null
  scan_wim "$page" boot "$wims/sources/boot.wim" '*/*'
  rm -f "$wims/sources/boot.wim"
  scan_wim "$page" install "$wims/sources/install.wim" ServerStandardEval/Server
  if [ "${KEEP_DOWNLOADS:-0}" != 1 ]; then rm -rf "$wims" "$iso"; fi
}

do_esd() {
  local source="$1" page catalog_link want_name want_sha256
  # The page names the build, so pin the file it measured. A newer catalog stops the run.
  case "$source" in
    win11-24h2)
      page="windows-11-24h2-consumer-esd-26100.4349" catalog_link="https://go.microsoft.com/fwlink/?linkid=2156292"
      want_name="26100.4349.250607-1500.ge_release_svc_refresh_CLIENTCONSUMER_RET_x64FRE_en-us.esd"
      want_sha256=ca2d2e563b9700f7ba0569c9dc05321b81e1495c52da06861c3dc88ef9ce6eab
      ;;
    win10-22h2)
      page="windows-10-22h2-consumer-esd-19045.3803" catalog_link="https://go.microsoft.com/fwlink/?linkid=841361"
      want_name="19045.3803.231204-0204.22h2_release_svc_refresh_CLIENTCONSUMER_RET_x64FRE_en-us.esd"
      want_sha256=0c8cc284d29d6b9bee19daa3fbb7bafd7536d98069c2cd0cc7055e2703eda7e9
      ;;
  esac
  local cat_dir="$work/catalog/$source" esd="$work/dl/$source.esd"
  start_summary "$page"
  rm -rf "$cat_dir"
  mkdir -p "$cat_dir"
  download "$cat_dir/products.cab" "$catalog_link"
  7z x -y -o"$cat_dir/x" "$cat_dir/products.cab" >/dev/null
  local url name size sha1
  IFS=$'\t' read -r url name size sha1 < <(py catalog "$cat_dir/x/products.xml" CLIENTCONSUMER_RET)
  {
    echo "catalog_link: $catalog_link"
    echo "catalog_url: $(cat "$cat_dir/products.cab.url")"
    echo "catalog_sha256: $(sha256sum "$cat_dir/products.cab" | cut -d' ' -f1)"
    echo "catalog_file_name: $name"
    echo "catalog_size: $size"
    echo "catalog_sha1: $sha1"
  } >> "$work/out/$page-summary.txt"
  [ "$name" = "$want_name" ] || die "$source catalog lists $name, expected $want_name"
  if [ -f "$esd" ] && [ "$(sha1sum "$esd" | cut -d' ' -f1)" != "${sha1,,}" ]; then rm -f "$esd"; fi
  [ -f "$esd" ] || download "$esd" "$url"
  [ "$(stat -c %s "$esd")" -eq "$size" ] || die "$source ESD is $(stat -c %s "$esd") bytes, the catalog says $size"
  [ "$(sha1sum "$esd" | cut -d' ' -f1)" = "${sha1,,}" ] || die "$source ESD SHA-1 does not match the catalog"
  [ "$(sha256sum "$esd" | cut -d' ' -f1)" = "$want_sha256" ] || die "$source ESD SHA-256 mismatch"
  file_facts "$page" "$catalog_link" "$esd"
  scan_wim "$page" esd "$esd" '*/WindowsPE' Core/Client Professional/Client
  rm -f "$esd.listing"
  if [ "${KEEP_DOWNLOADS:-0}" != 1 ]; then rm -f "$esd"; fi
}

do_winpe() {
  local page="winpe-10.1.26100.9457"
  local sha256=fbcbdb1c6651ab3a69384e9d4f95f2c02321318603849453b252e21e827c8197
  start_summary "$page"
  bash "$here/../winpe/reproduce.sh" "$work/winpe" >/dev/null
  local wim="$work/winpe/wim/054936166468ba70637f181a5626cfb8ec62b4af/filad61cf00c94775125d186add4ac43371"
  [ "$(sha256sum "$wim" | cut -d' ' -f1)" = "$sha256" ] || die "winpe.wim SHA-256 mismatch"
  echo "setup_url: $(cat "$work/winpe/dl/setup-url.txt")" >> "$work/out/$page-summary.txt"
  scan_wim "$page" winpe "$wim" '*/*'
}

mkdir -p "$work/dl" "$work/out" "$work/inf"
for source in "${sources[@]}"; do
  case "$source" in
    server2025) do_iso ;;
    win11-24h2 | win10-22h2) do_esd "$source" ;;
    winpe) do_winpe ;;
  esac
done
for source in "${sources[@]}"; do
  case "$source" in
    server2025) page="windows-server-2025-eval-26100.1742" ;;
    win11-24h2) page="windows-11-24h2-consumer-esd-26100.4349" ;;
    win10-22h2) page="windows-10-22h2-consumer-esd-19045.3803" ;;
    winpe) page="winpe-10.1.26100.9457" ;;
  esac
  echo "# $page"
  cat "$work/out/$page-summary.txt"
done
echo "Outputs in $work/out"
