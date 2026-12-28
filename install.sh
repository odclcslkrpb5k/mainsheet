#!/usr/bin/env bash
# Install Mainsheet into ~/.local (no root needed):
#
#   curl -fsSL https://raw.githubusercontent.com/odclcslkrpb5k/mainsheet/main/install.sh | bash
#
# Environment (all optional):
#   MAINSHEET_VERSION=<hash>  install that release instead of the latest
#   MAINSHEET_PREFIX=<dir>    install under <dir> instead of ~/.local
#   MAINSHEET_UNINSTALL=1     remove what a previous install put under the prefix
#   MAINSHEET_ANY_OS=1        skip the Ubuntu 26.04 check
#   MAINSHEET_FROM=<dir>      install this checkout's own build from <dir> (tools/install); its
#                             files come from your own build, so no signature is asked for
#
# A release's SHA256SUMS is signed (ssh-keygen -Y sign, namespace mainsheet-release) with the key
# whose public half is below; the installer refuses a release whose signature or sums do not
# verify, and installs exactly the files the signed sums list. This protects the release files;
# it cannot protect against a compromise of this repository, which serves this script too.
#
# Everything is inside main(), called on the last line: if the download of this script is cut
# short, bash has nothing complete to run.
set -euo pipefail

main() {
  local repo=odclcslkrpb5k/mainsheet
  # The release signing key (docs/plan.md §10): the public half; the private half never leaves
  # the workstation that builds releases.
  local signer_key='ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAIGcgCxxc9b1U9xcpyrIGagBMULYMMjP5gXG/IEWNB0mj'
  local prefix=${MAINSHEET_PREFIX:-$HOME/.local}
  local version=${MAINSHEET_VERSION:-}

  say() { printf '%s\n' "$*" >&2; }
  die() { say "mainsheet install: $*"; exit 1; }
  # fetch PROTOCOLS URL FILE. A connection that takes 20 seconds to open, or then carries less than
  # 1000 bytes a second for 30, is given up and tried again, 3 times: one that stalls would
  # otherwise hold the installer for ever (seen 2026-12-28).
  fetch() {
    curl -fsSL --proto "$1" --tlsv1.2 --connect-timeout 20 --speed-limit 1000 --speed-time 30 \
      --retry 3 --retry-all-errors -o "$3" "$2" || die "download failed: $2"
  }

  # The prefix goes verbatim into the .desktop Exec line and a sed replacement: allow only
  # characters that need no quoting in either.
  [[ $prefix == /* && ! $prefix =~ [^A-Za-z0-9/._+-] ]] \
    || die "install location must be an absolute path of [A-Za-z0-9/._+-]: $prefix"
  [[ -z $version || $version =~ ^[0-9a-f]{12}$ ]] \
    || die "MAINSHEET_VERSION must be a 12-character build hash, got: $version"
  local manifest=$prefix/share/mainsheet/installed

  if [[ -n ${MAINSHEET_UNINSTALL:-} ]]; then
    [[ -f $manifest ]] || die "nothing to remove: no $manifest"
    local path
    while IFS= read -r path; do
      [[ $path == "$prefix"/* && $path != *..* ]] && rm -f -- "$path"
    done <"$manifest"
    rm -f -- "$manifest"
    rmdir -- "$prefix/share/mainsheet" "$prefix/share/doc/mainsheet" 2>/dev/null || true
    if command -v update-desktop-database >/dev/null; then
      update-desktop-database "$prefix/share/applications" 2>/dev/null || true
    fi
    say "removed Mainsheet from $prefix"
    return 0
  fi

  local src
  if [[ -n ${MAINSHEET_FROM:-} ]]; then
    src=$MAINSHEET_FROM
    (cd "$src" && sha256sum --quiet --strict -c SHA256SUMS) || die "checksum mismatch in $src"
  else
    [[ $(uname -m) == x86_64 ]] || die "release binaries are x86_64 only (this is $(uname -m))"
    if [[ -z ${MAINSHEET_ANY_OS:-} ]]; then
      local id="" ver=""
      if [[ -r /etc/os-release ]]; then
        # shellcheck source=/dev/null # the system's, not ours to follow
        id=$(. /etc/os-release && printf '%s' "${ID:-}")
        # shellcheck source=/dev/null
        ver=$(. /etc/os-release && printf '%s' "${VERSION_ID:-}")
      fi
      [[ $id == ubuntu && $ver == 26.04 ]] || die "release binaries are built for Ubuntu 26.04;
this is ${id:-unknown} ${ver:-}. They may not start here. To try anyway: MAINSHEET_ANY_OS=1.
Or build from source: see https://github.com/$repo#development"
    fi
    local c
    for c in curl sha256sum ssh-keygen; do
      command -v "$c" >/dev/null || die "$c is required"
    done

    local base proto='=https'
    if [[ -n $version ]]; then
      base=https://github.com/$repo/releases/download/$version
    else
      base=https://github.com/$repo/releases/latest/download
    fi
    # For tools/test-install only: a local release signed with a throwaway key.
    if [[ -n ${MAINSHEET_TEST_BASE:-} ]]; then
      [[ ${MAINSHEET_TEST_BASE} == file:///* ]] || die "MAINSHEET_TEST_BASE must be a file:// URL"
      base=$MAINSHEET_TEST_BASE proto='=file'
      signer_key=${MAINSHEET_TEST_SIGNER_KEY:?MAINSHEET_TEST_BASE needs MAINSHEET_TEST_SIGNER_KEY}
    fi
    [[ -n $signer_key ]] || die "no release has been published yet (the signing key is not set)"

    src=$(mktemp -d)
    # Expanded now: `src` is local and gone by the time the EXIT trap runs.
    # shellcheck disable=SC2064 # expanded now on purpose (above)
    trap "rm -rf '$src'" EXIT
    local f
    for f in SHA256SUMS SHA256SUMS.sig; do
      fetch "$proto" "$base/$f" "$src/$f"
    done
    printf 'mainsheet-release %s\n' "$signer_key" >"$src/.signers"
    ssh-keygen -Y verify -f "$src/.signers" -I mainsheet-release -n mainsheet-release \
      -s "$src/SHA256SUMS.sig" <"$src/SHA256SUMS" >/dev/null 2>&1 \
      || die "the release's signature does not verify: not installing it"
    local name
    while read -r _sum name; do
      [[ $name =~ ^[A-Za-z0-9][A-Za-z0-9._-]*$ ]] || die "unexpected file name in SHA256SUMS: $name"
      fetch "$proto" "$base/$name" "$src/$name"
    done <"$src/SHA256SUMS"
    (cd "$src" && sha256sum --quiet --strict -c SHA256SUMS) || die "checksum mismatch"
  fi

  # Where each listed file goes: programs (mainsheet, mainsheet-<format>...), the desktop file,
  # the icon, and the licence texts. Anything else in a release is refused.
  local bindir=$prefix/bin appdir=$prefix/share/applications
  local icondir=$prefix/share/icons/hicolor/scalable/apps docdir=$prefix/share/doc/mainsheet
  local name dest got="" names=() dests=() i
  # Every name is placed before anything is written, so a bad release installs nothing.
  while read -r _sum name; do
    # Checked here, for every source: a name with a slash or .. would place a file elsewhere.
    [[ $name =~ ^[A-Za-z0-9][A-Za-z0-9._-]*$ ]] || die "unexpected file name in SHA256SUMS: $name"
    case $name in
      mainsheet | mainsheet-[a-z0-9]*) dest=$bindir/$name ;;
      mainsheet.desktop.in) dest=$appdir/mainsheet.desktop ;;
      # Kept beside the install, not where desktops look: enabling it is the user's choice.
      mainsheet.thumbnailer.in) dest=$prefix/share/mainsheet/mainsheet.thumbnailer ;;
      mainsheet.svg) dest=$icondir/mainsheet.svg ;;
      LICENSE | THIRD-PARTY-NOTICES.md) dest=$docdir/$name ;;
      *) die "unexpected file in the release: $name" ;;
    esac
    names+=("$name")
    dests+=("$dest")
  done <"$src/SHA256SUMS"
  mkdir -p "$bindir" "$appdir" "$icondir" "$docdir" "$prefix/share/mainsheet"
  # The manifest comes first, so an install that fails partway can still be removed.
  printf '%s\n' "${dests[@]}" >"$manifest"
  for i in "${!names[@]}"; do
    name=${names[$i]} dest=${dests[$i]}
    # Copy beside the target, then rename over it: atomic, and running instances keep the old
    # file instead of seeing a half-written one.
    if [[ $name == mainsheet.desktop.in || $name == mainsheet.thumbnailer.in ]]; then
      sed "s|@BIN@|$bindir/mainsheet|g" "$src/$name" >"$dest.new"
    else
      cp -- "$src/$name" "$dest.new"
    fi
    if [[ $dest == "$bindir"/* ]]; then chmod 755 "$dest.new"; else chmod 644 "$dest.new"; fi
    mv -f -- "$dest.new" "$dest"
  done
  [[ -x $bindir/mainsheet ]] || die "the release has no mainsheet program"
  got=$("$bindir/mainsheet" --version) || die "the installed program does not run here"
  if command -v update-desktop-database >/dev/null; then
    update-desktop-database "$appdir" 2>/dev/null || true
  fi

  say "installed $got under $prefix"
  # Suggested, never done (docs/plan.md §10): the choice of default viewer is the user's.
  local types
  types=$(sed -n 's/^MimeType=//p' "$src/mainsheet.desktop.in" 2>/dev/null | tr ';' ' ')
  if [[ -n $types ]]; then
    say "To make it the default viewer:"
    say "  xdg-mime default mainsheet.desktop $types"
  fi
  # Suggested, never done: a thumbnailer is run by file managers on every document they list, so
  # turning it on is the user's decision too.
  if [[ -f $prefix/share/mainsheet/mainsheet.thumbnailer ]]; then
    say "To let file managers make thumbnails with Mainsheet's confined renderer:"
    say "  mkdir -p ~/.local/share/thumbnailers && cp $prefix/share/mainsheet/mainsheet.thumbnailer ~/.local/share/thumbnailers/"
  fi
}

main "$@"
