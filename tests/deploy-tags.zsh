#!/bin/zsh
# Run the real deploy script with disposable Git repositories and fake services.
set -eu
script=${0:A:h:h}/deployToProd.sh
sandbox=$(mktemp -d "${TMPDIR:-/tmp}/heron-tag-test.XXXXXXXX")
trap 'rm -rf -- "$sandbox"' EXIT
cd "$sandbox"
git init -q --bare remote.git
git init -q app
mkdir -p bin app/templates/email
cp "$script" app/
echo template > app/templates/email/verify_token.hbs
echo template > app/templates/email/verify_token_text.hbs
export LOG="$sandbox/commands"
cat > bin/mock <<'MOCK'
#!/bin/sh
echo "$0 $*" >> "$LOG"
case "$*" in
  *systemctl*) test "${FAIL_RESTART:-0}" = 0 ;;
esac
MOCK
chmod +x bin/mock
for tool in docker ssh rsync; do ln -s mock "bin/$tool"; done
export PATH="$sandbox/bin:$PATH"
cd app
git config user.email deploy@example.invalid
git config user.name 'Deployment test'
git config tag.gpgSign false
git config commit.gpgSign false
git remote add origin "$sandbox/remote.git"
git add .
git commit -qm fixture
touch unsaved
if zsh deployToProd.sh > "$sandbox/log" 2>&1; then exit 1; fi
[[ ! -e "$LOG" ]]
rm unsaved
if FAIL_RESTART=1 zsh deployToProd.sh > "$sandbox/log" 2>&1; then exit 1; fi
grep -q 'Restart failed' "$sandbox/log"
[[ -z "$(git tag)" ]]
: > "$LOG"
zsh deployToProd.sh
tag=$(git tag)
[[ "$tag" == prod/*-"$(git rev-parse --short=12 HEAD)" ]]
[[ "$(git cat-file -t "$tag")" == tag ]]
[[ "$(git --git-dir=../remote.git rev-parse "$tag^{}")" == "$(git rev-parse HEAD)" ]]
[[ "$(grep -c 'bash -e ./restart.sh' "$LOG")" == 1 ]]
git commit --allow-empty -qm second
git remote set-url --push origin "$sandbox/missing.git"
if zsh deployToProd.sh > "$sandbox/log" 2>&1; then exit 1; fi
grep -q 'Retry publishing the local tag' "$sandbox/log"
[[ "$(git tag --points-at HEAD)" == prod/* ]]
echo 'Deployment tag checks passed'
