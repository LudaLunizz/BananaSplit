#!/bin/sh
# sign-release.sh --release signs only files built from the commit the tag
# names in the clone it runs from. A stand-in for gh hands it the files of a
# release.yml run: built from another commit (a moved tag, or an altered
# release.yml run from a branch) it must stop before signing; built from the
# tag's commit it signs them. Needs openssl, git, sha256sum.
set -eu
SCRIPT=$(cd "$(dirname "$0")" && pwd)/sign-release.sh
W=$(mktemp -d)
trap 'rm -rf "$W"' EXIT
fail() { echo "test-sign-release.sh: $*" >&2; exit 1; }

# a clone of its own: the script, a release.rs with a test key, the tag
mkdir -p "$W/repo/linux/packaging" "$W/repo/core/src" "$W/bin" "$W/run"
cp "$SCRIPT" "$W/repo/linux/packaging/"
openssl genpkey -algorithm ed25519 -out "$W/key.pem" 2>/dev/null
PUB=$(openssl pkey -in "$W/key.pem" -pubout -outform DER | tail -c 32 | od -An -v -tx1 | tr -d ' \n')
printf 'pub const SIGNING_KEY: &str = "%s";\npub const BACKUP_SIGNING_KEY: &str = "%s";\n' "$PUB" "$PUB" \
  > "$W/repo/core/src/release.rs"
git -C "$W/repo" init -q
git -C "$W/repo" add -A
git -C "$W/repo" -c user.name=test -c user.email=test@example.invalid commit -qm test
git -C "$W/repo" tag v9.9.9
TAGGED=$(git -C "$W/repo" rev-parse HEAD)

# the files the run left
echo package > "$W/run/bananasplit-9.9.9.deb"
(cd "$W/run" && sha256sum -- * > SHA256SUMS.txt)

# gh: no release yet, one run (built from $HEAD_SHA), its files; a release
# it makes is copied to $W/made
cat > "$W/bin/gh" <<'EOF'
#!/bin/sh
for last; do :; done
case "$1 $2" in
  "release view") exit 1 ;;
  "api repos/LudaLunizz/BananaSplit/actions/artifacts?name=bananasplit-v9.9.9") echo 42 ;;
  "api repos/LudaLunizz/BananaSplit/actions/runs/42")
    echo ".github/workflows/release.yml workflow_dispatch success LudaLunizz/BananaSplit $HEAD_SHA" ;;
  "run download") mkdir -p "$last" && cp "$RUN_FILES"/* "$last/" ;;
  "release create") mkdir -p "$MADE" && for f; do [ -f "$f" ] && cp "$f" "$MADE/"; done; exit 0 ;;
  *) echo "gh stand-in: not expected: $*" >&2; exit 1 ;;
esac
EOF
chmod +x "$W/bin/gh"

sign() {
  PATH="$W/bin:$PATH" HEAD_SHA=$1 RUN_FILES="$W/run" MADE="$W/made" BANANASPLIT_SIGNING_KEY="$W/key.pem" \
    sh "$W/repo/linux/packaging/sign-release.sh" --release v9.9.9 > "$W/out" 2>&1
}

if sign 0123456789abcdef0123456789abcdef01234567; then
  cat "$W/out" >&2
  fail "signed a build of another commit"
fi
grep -q "not a successful run of release.yml on v9.9.9's commit $TAGGED" "$W/out" || { cat "$W/out" >&2; fail "wrong reason"; }
[ ! -e "$W/made" ] || fail "made a release from a build of another commit"

# (sign-release.sh checks the signature with the key before it writes it)
sign "$TAGGED" || { cat "$W/out" >&2; fail "did not sign the build of the tag's commit"; }
[ -s "$W/made/SHA256SUMS.txt.sig" ] || fail "no signature"
grep -qx "# BananaSplit 9.9.9" "$W/made/SHA256SUMS.txt" || fail "the list does not name its version"
echo "test-sign-release.sh: ok (another commit refused, the tag's commit signed)"
