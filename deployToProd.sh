#!/bin/zsh
set -e
set -o pipefail
cd "${0:A:h}"

# Freeze every build and upload input at the commit the production tag names.
repo=$PWD
commit=$(git rev-parse --verify 'HEAD^{commit}')
if [[ -n "$(git status --porcelain --untracked-files=normal)" ]]; then
  echo "Uncommitted changes found. Commit or stash them before deploying." >&2
  exit 1
fi
git remote get-url --push origin >/dev/null
git var GIT_COMMITTER_IDENT >/dev/null
snapshot=$(mktemp -d "${TMPDIR:-/tmp}/heron-deploy.XXXXXXXX")
trap 'rm -rf -- "$snapshot"' EXIT
git archive "$commit" | tar -x -C "$snapshot"
cd "$snapshot"

# Heron reads both verification templates from disk when a user registers.
for template in templates/email/verify_token{,_text}.hbs; do
  if [[ ! -s "$template" ]]; then
    echo "Missing or empty verification template: $template" >&2
    exit 1
  fi
done

# ----------------------------

# Config

# ----------------------------

APP_NAME="rv_api"
REMOTE="upload"
REMOTE_BASE="git/rv_api"
DATE="$(date +%Y-%m-%d)"
RELEASE_DIR="releases/$DATE"
CURRENT_LINK="$REMOTE_BASE/current"

# ----------------------------

# Build Linux binary via Docker

# ----------------------------

docker buildx build \
  --platform linux/amd64 -t rv_api .

docker rm rv_api-container 2>/dev/null || true

docker create --name rv_api-container --platform linux/amd64 rv_api
docker cp rv_api-container:/usr/src/app/target/release/heron ./rv_api
docker rm rv_api-container
#container run --rm -it \
#  --memory 8g \
#  --volume "$(pwd)":/usr/src/app \
#  --workdir /usr/src/app \
#  docker.io/library/rust:1.92 \
#  bash -c "
#    apt-get update && \
#    apt-get install -y libsqlite3-dev musl-tools pkg-config build-essential && \
#    source /usr/local/cargo/env && \
#    rustup target add x86_64-unknown-linux-gnu && \
#    rustup target add x86_64-unknown-linux-musl && \
#    cargo build --release --target x86_64-unknown-linux-musl
#  "



# ----------------------------

# Prepare remote release dir

# (mutable within the day)

# ----------------------------
echo "Making release Dir"
ssh $REMOTE "
mkdir -p $REMOTE_BASE/releases &&
rm -rf $REMOTE_BASE/$RELEASE_DIR &&
mkdir -p $REMOTE_BASE/$RELEASE_DIR
"

# ----------------------------

# Sync release artifacts

# ----------------------------

echo "Syncing Directories" 
rsync -a --progress  migrations/  ${REMOTE}:$REMOTE_BASE/$RELEASE_DIR/migrations
rsync -a --progress templates/ "${REMOTE}:$REMOTE_BASE/$RELEASE_DIR/templates/"
ssh "$REMOTE" "
  cd '$REMOTE_BASE/$RELEASE_DIR' &&
  test -s templates/email/verify_token.hbs &&
  test -s templates/email/verify_token_text.hbs
" || { echo "Release is missing verification email templates" >&2; exit 1; }
echo "Sending rv_api"
rsync -a --progress  rv_api       ${REMOTE}:$REMOTE_BASE/$RELEASE_DIR/rv_api
echo "Sending restart.sh ${REMOTE}:$REMOTE_BASE/$RELEASE_DIR/ "
rsync -a --progress  restart.sh  ${REMOTE}:$REMOTE_BASE/$RELEASE_DIR/restart.sh

rsync -a --progress "${REMOTE}:$REMOTE_BASE/local_database.db" "$repo/db_backup.db"


# ----------------------------

# Activate release atomically

# ----------------------------

echo "Activating Release" 

ssh $REMOTE "cd $REMOTE_BASE && chmod +x $RELEASE_DIR/rv_api $RELEASE_DIR/restart.sh "

ssh "$REMOTE" "
  cd '$REMOTE_BASE' &&
  { test ! -e templates || test -L templates; } &&
  ln -sfn '$RELEASE_DIR/templates' templates &&
  test -r templates/email/verify_token.hbs &&
  test -r templates/email/verify_token_text.hbs
" || { echo "Could not activate verification email templates" >&2; exit 1; }
ssh $REMOTE "cd $REMOTE_BASE && ln -sfn $RELEASE_DIR/migrations migrations "
ssh $REMOTE "cd $REMOTE_BASE && ln -sfn $RELEASE_DIR/rv_api rv_api "
ssh $REMOTE "cd $REMOTE_BASE && ln -sfn $RELEASE_DIR/restart.sh restart.sh "


# ----------------------------

# Restart service

# ----------------------------

# Wait for the restart instead of tagging a background job that might fail.
ssh -x "$REMOTE" "
  cd '$REMOTE_BASE' &&
  bash -e ./restart.sh >> rv_api.log 2>&1 &&
  systemctl is-active --quiet rv_api.service
" || { echo "Restart failed. No production tag created. Check rv_api.log." >&2; exit 1; }

cd "$repo"
tag="prod/$(date -u +%Y%m%dT%H%M%SZ)-${commit[1,12]}"
if ! git tag -a "$tag" "$commit" -m "Deployed Heron to production ($REMOTE_BASE/$RELEASE_DIR)"; then
  echo "Production is running $commit, but creating $tag failed." >&2
  exit 1
fi
if ! git push origin "refs/tags/${tag}:refs/tags/$tag"; then
  echo "Production is running $commit. Retry publishing the local tag with:" >&2
  echo "git push origin refs/tags/${tag}:refs/tags/$tag" >&2
  exit 1
fi
echo "Deploy complete: $tag"
