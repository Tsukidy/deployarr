#!/bin/sh
# Stands in for the MSVC compiler and archiver in `cargo xtask agent-clippy`.
# It compiles nothing. It creates each output it is asked for as an empty file.
set -eu

create() {
    mkdir -p -- "$(dirname -- "$1")"
    : >"$1"
}

previous=
for argument in "$@"; do
    if [ "$previous" = -o ]; then
        create "$argument"
    fi
    case "$argument" in
    -Fo?* | /Fo?*) create "${argument#?Fo}" ;;
    -out:?* | /out:?* | -OUT:?* | /OUT:?*) create "${argument#?????}" ;;
    esac
    previous=$argument
done
