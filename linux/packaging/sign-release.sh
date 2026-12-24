#!/bin/sh
# Signs a release's SHA256SUMS.txt for the in-app updater, which installs a
# release only when SHA256SUMS.txt.sig is the Ed25519 signature of it made
# with the release key (its public half is SIGNING_KEY in core/src/release.rs).
#
#   packaging/sign-release.sh --release v2.8.3   make the release (gh): take the files
#                                                the release workflow left for the tag,
#                                                check and sign SHA256SUMS.txt, publish
#                                                them as a pre-release under your account
#                                                (if the release exists: sign its
#                                                SHA256SUMS.txt, upload SHA256SUMS.txt.sig)
#   packaging/sign-release.sh SHA256SUMS.txt 2.8.25
#                                                write SHA256SUMS.txt.sig next to it
#   packaging/sign-release.sh --new-key          make a release key (prints its public half)
#
# Before signing, two lines go above the checksums: "# BananaSplit <version>"
# (the updater from 2.8.25 installs a list only for the version it names) and
# "# signed <day>". sha256sum --check skips lines starting with #.
#
# The key: $BANANASPLIT_SIGNING_KEY, or ~/.config/bananasplit-release/signing-key.pem.
# The backup key (BACKUP_SIGNING_KEY, kept offline on another drive) is
# accepted too: point BANANASPLIT_SIGNING_KEY at it only to replace the key.
# Keep it on your own computer and back it up. Never put it on GitHub (not
# as a secret either): the signature is what tells a real release from one
# made by someone who got into the GitHub account. Without the key, no new
# release can be installed by the updater (users install one by hand).
#
# Needs: openssl 1.1.1 or newer, od; gh, git and sha256sum for --release.
set -eu
umask 077
HERE=$(cd "$(dirname "$0")" && pwd)
KEY=${BANANASPLIT_SIGNING_KEY:-${XDG_CONFIG_HOME:-$HOME/.config}/bananasplit-release/signing-key.pem}
fail() { echo "sign-release.sh: $*" >&2; exit 1; }
command -v openssl >/dev/null || fail "needs openssl"

hex() { od -An -v -tx1 | tr -d ' \n'; }
public_key() { openssl pkey -in "$KEY" -pubout -outform DER | tail -c 32 | hex; }

if [ "${1:-}" = --new-key ]; then
  [ -e "$KEY" ] && fail "$KEY already exists (a new key would make every installed BananaSplit refuse new releases)"
  mkdir -p "$(dirname "$KEY")"
  openssl genpkey -algorithm ed25519 -out "$KEY"
  echo "made $KEY; back it up. Its public key, for SIGNING_KEY in core/src/release.rs:"
  public_key
  echo
  exit 0
fi

[ -f "$KEY" ] || fail "no release key at $KEY (set BANANASPLIT_SIGNING_KEY)"
PUB=$(public_key)
# the keys the updater checks against, in this checkout
WANT=$(sed -n 's/^pub const SIGNING_KEY: &str = "\([0-9a-f]*\)";$/\1/p' "$HERE/../../core/src/release.rs")
BACKUP=$(sed -n 's/^pub const BACKUP_SIGNING_KEY: &str = "\([0-9a-f]*\)";$/\1/p' "$HERE/../../core/src/release.rs")
[ -n "$WANT" ] && [ -n "$BACKUP" ] || fail "no SIGNING_KEY / BACKUP_SIGNING_KEY found in core/src/release.rs"
[ "$PUB" = "$WANT" ] || [ "$PUB" = "$BACKUP" ] \
  || fail "$KEY is not a release key in core/src/release.rs ($PUB, the updater wants $WANT or the backup $BACKUP)"

# The files a checksum list is for (its # lines left out).
listed_files() { awk '!/^#/ { sub(/^\*/, "", $2); print $2 }' "$1"; }

# Put "# BananaSplit <version>" and "# signed <today, UTC>" above the
# checksums of $1 (replacing such lines from an earlier run).
stamp() {
  sums=$1 version=$2
  printf '%s' "$version" | grep -Eq '^[0-9]+(\.[0-9]+){1,3}$' || fail "\"$version\" is not a version (2.8.25)"
  { echo "# BananaSplit $version"; echo "# signed $(date -u +%Y-%m-%d)"; grep -v '^#' "$sums"; } > "$sums.new"
  mv "$sums.new" "$sums"
}

sign() {
  sums=$1
  [ -s "$sums" ] || fail "$sums is empty or missing"
  openssl pkeyutl -sign -rawin -inkey "$KEY" -in "$sums" -out "$sums.sig.bin"
  openssl pkey -in "$KEY" -pubout -out "$sums.pub.pem"
  openssl pkeyutl -verify -rawin -pubin -inkey "$sums.pub.pem" -in "$sums" -sigfile "$sums.sig.bin" >/dev/null \
    || fail "the signature does not verify"
  { hex < "$sums.sig.bin"; echo; } > "$sums.sig"
  rm -f "$sums.sig.bin" "$sums.pub.pem"
  [ "$(tr -d '\n' < "$sums.sig" | wc -c)" -eq 128 ] || fail "unexpected signature length"
  echo "signed:"
  sed 's/^/  /' "$sums"
}

case "${1:-}" in
  --release)
    TAG=${2:-}
    [ -n "$TAG" ] || fail "--release needs a tag (v2.8.1)"
    # the version the updater reads from the file names: v2.9.17 and the old
    # 0.2.9.17 style (release.yml takes both) are both 2.9.17
    VER=${TAG#v}
    case $TAG in 0.*) VER=${TAG#0.} ;; esac
    command -v gh >/dev/null || fail "--release needs gh (GitHub's command line)"
    command -v sha256sum >/dev/null || fail "--release needs sha256sum"
    command -v git >/dev/null || fail "--release needs git"
    REPO=LudaLunizz/BananaSplit
    # Only files built from the commit the tag names in this clone are
    # signed: someone who got into the GitHub account could move the tag
    # there, or run an altered release.yml from a branch.
    COMMIT=$(git -C "$HERE" rev-parse --verify --quiet "refs/tags/$TAG^{commit}") \
      || fail "no tag $TAG in this clone ($HERE): tag the commit you checked (do not fetch GitHub's tag)"
    # the release, its notes and its source archives follow GitHub's tag
    REMOTE=$(gh api "repos/$REPO/commits/$TAG" --jq .sha) || fail "GitHub has no $TAG"
    [ "$REMOTE" = "$COMMIT" ] || fail "GitHub's $TAG is $REMOTE, not this clone's $COMMIT"
    WORK=$(mktemp -d)
    trap 'rm -rf "$WORK"' EXIT
    NAME="bananasplit-$TAG"
    # The files release.yml left for the tag, into $1: from the newest
    # finished, successful run of release.yml in this repository (a pull
    # request's run could leave files of the same name) that built $COMMIT;
    # newer runs of something else (a dispatch from main) are passed over.
    # Sets RUN; empty when there are none (expired after 90 days, or not run).
    run_files() {
      RUNS=$(gh api "repos/$REPO/actions/artifacts?name=$NAME" \
        --jq '[.artifacts[] | select(.expired | not)] | sort_by(.created_at) | reverse | .[].workflow_run.id')
      RUN=
      [ -n "$RUNS" ] || return 0
      for R in $RUNS; do
        FROM=$(run_from "$R") || continue
        case "$FROM" in
          ".github/workflows/release.yml push success $REPO $COMMIT" | ".github/workflows/release.yml workflow_dispatch success $REPO $COMMIT") RUN=$R; break ;;
        esac
      done
      [ -n "$RUN" ] || fail "$NAME is from run(s) $RUNS (newest: $FROM), not a successful run of release.yml on $TAG's commit $COMMIT (start a rebuild with --ref $TAG)"
      gh run download "$RUN" --repo "$REPO" --name "$NAME" --dir "$1"
    }
    # what built run $1: ".github/workflows/release.yml <event> <result> <repository> <commit>"
    run_from() {
      gh api "repos/$REPO/actions/runs/$1" \
        --jq '"\(.path) \(.event) \(.conclusion) \(.head_repository.full_name) \(.head_sha)"'
    }
    if gh release view "$TAG" --repo "$REPO" >/dev/null 2>&1; then
      # a release that exists already (the workflow made them up to 2.8.2)
      gh release download "$TAG" --repo "$REPO" --pattern SHA256SUMS.txt --dir "$WORK"
      # the files the checksums are for are the ones the release has
      for f in $(listed_files "$WORK/SHA256SUMS.txt"); do
        gh release view "$TAG" --repo "$REPO" --json assets --jq '.assets[].name' | grep -qx "$f" \
          || fail "SHA256SUMS.txt lists $f, which the release does not have"
      done
      # and they are what the list says
      mkdir "$WORK/files"
      for f in $(listed_files "$WORK/SHA256SUMS.txt"); do
        gh release download "$TAG" --repo "$REPO" --pattern "$f" --dir "$WORK/files"
      done
      (cd "$WORK/files" && sha256sum --check --quiet --strict ../SHA256SUMS.txt) \
        || fail "$TAG's files don't match its SHA256SUMS.txt"
      # The list itself is on the same release: someone who swapped a file
      # could have changed its line too. Compare it with what the release
      # workflow built (files on the release can be replaced by hand; a
      # run's files only by running release.yml again).
      # Any successful run of release.yml for the tag will do: builds are
      # not byte for byte the same, and the release may be from an earlier
      # run than the newest.
      RUNS=$(gh api "repos/$REPO/actions/artifacts?name=$NAME" \
        --jq '[.artifacts[] | select(.expired | not)] | sort_by(.created_at) | reverse | .[].workflow_run.id')
      MATCH=
      CHECKED=0
      OTHER=
      for RUN in $RUNS; do
        FROM=$(run_from "$RUN") || continue
        case "$FROM" in
          ".github/workflows/release.yml push success $REPO $COMMIT" | ".github/workflows/release.yml workflow_dispatch success $REPO $COMMIT") ;;
          *) OTHER="$OTHER $RUN"; continue ;;
        esac
        # (one that cannot be downloaded: try the next)
        gh run download "$RUN" --repo "$REPO" --name "$NAME" --dir "$WORK/run-$RUN" || continue
        [ -s "$WORK/run-$RUN/SHA256SUMS.txt" ] || continue
        CHECKED=$((CHECKED + 1))
        if [ "$(grep -v '^#' "$WORK/SHA256SUMS.txt" | sort)" = "$(grep -v '^#' "$WORK/run-$RUN/SHA256SUMS.txt" | sort)" ]; then
          MATCH=$RUN
          break
        fi
      done
      # BANANASPLIT_SIGN_UNCHECKED only stands in for a build there is no
      # copy of any more; a list that a build there is does not match is
      # never signed
      if [ -n "$MATCH" ]; then
        echo "$TAG's SHA256SUMS.txt is the one release.yml run $MATCH built"
      elif [ "$CHECKED" -gt 0 ]; then
        fail "$TAG's SHA256SUMS.txt is not one that a successful release.yml run built"
      elif [ -n "$OTHER" ]; then
        # only builds of something else are left: never sign unchecked then
        fail "the only release.yml files for $TAG are from runs of other commits or failed runs:$OTHER"
      elif [ "${BANANASPLIT_SIGN_UNCHECKED:-}" != 1 ]; then
        fail "no files of release.yml left for $TAG to compare its SHA256SUMS.txt with (they expire after 90 days); check its checksums another way, then run again with BANANASPLIT_SIGN_UNCHECKED=1"
      fi
      stamp "$WORK/SHA256SUMS.txt" "$VER"
      sign "$WORK/SHA256SUMS.txt"
      gh release upload "$TAG" --repo "$REPO" --clobber "$WORK/SHA256SUMS.txt" "$WORK/SHA256SUMS.txt.sig"
      echo "uploaded SHA256SUMS.txt and its .sig to $TAG; untick pre-release when it is ready for everyone"
      exit 0
    fi
    # No release yet: only for a commit whose CI passed (release.yml runs no
    # tests, and a later push to main can cancel the commit's own CI run)
    GREEN=$(gh api "repos/$REPO/actions/workflows/ci.yml/runs?head_sha=$COMMIT&status=success" --jq '.total_count')
    [ "${GREEN:-0}" -gt 0 ] || fail "CI (ci.yml) has not passed on $TAG's commit $COMMIT: run it there first"
    # Make it from the files the release workflow left.
    run_files "$WORK/files"
    [ -n "$RUN" ] || fail "no release files for $TAG: has the release workflow finished for it?"
    cd "$WORK/files"
    [ -s SHA256SUMS.txt ] || fail "run $RUN left no SHA256SUMS.txt"
    sha256sum --check --quiet --strict SHA256SUMS.txt || fail "run $RUN's files don't match its SHA256SUMS.txt"
    # exactly the files the checksums are for
    listed=$(listed_files SHA256SUMS.txt | sort)
    present=$(ls | grep -vx SHA256SUMS.txt | sort || true)
    [ "$listed" = "$present" ] || fail "run $RUN's files are not the ones its SHA256SUMS.txt lists"
    stamp SHA256SUMS.txt "$VER"
    sign SHA256SUMS.txt
    # from the clone, not from $WORK: gh-guard only lets a release be made
    # from a clone of the repo (so gh-preflight can check what goes up)
    (cd "$HERE" && gh release create "$TAG" --repo "$REPO" "$WORK/files"/* \
      --title "BananaSplit $VER" --generate-notes --prerelease --verify-tag)
    echo "made $TAG as a pre-release under your GitHub account, signed; write its notes, then untick pre-release when it is ready for everyone"
    ;;
  ""|-*)
    sed -n '2,28p' "$0" | sed 's/^# \{0,1\}//'
    exit 2
    ;;
  *)
    [ -n "${2:-}" ] || fail "which version is $1 for? sign-release.sh $1 2.8.25"
    stamp "$1" "$2"
    sign "$1"
    echo "wrote $1 (with its version line) and $1.sig: upload both to the release"
    ;;
esac
