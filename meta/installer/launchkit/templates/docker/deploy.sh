#!/bin/sh
# Run from the extracted project on the Docker host.
set -eu
cd -P "$(dirname "$0")"
image='__IMAGE__'
case "${1:-}" in
  ""|--stdin) ;;
  # Keep Compose from consuming the rest of a script streamed over SSH.
  --prepare|--start|--upgrade) exec </dev/null ;;
  *) echo 'Usage: sh deploy.sh [--prepare | --stdin | --start | --upgrade]' >&2; exit 2 ;;
esac
docker compose version >/dev/null
docker compose config --quiet

# A ZIP extracted with umask 077 is unreadable by UID 10001 on Linux.
# Bind only the children of this private directory. Never chmod the export.
invalid_inputs() {
  echo 'Cannot prepare private team files. Extract the ZIP in a fresh private directory on the Docker host.' >&2
  exit 1
}
inputs=./.forge-inputs
files='deployment.json config/mob.toml config/console.toml config/connections.json config/access.toml'
[ ! -L team ] && [ ! -L team/config ] || invalid_inputs
for file in $files; do
  [ -f "team/$file" ] && [ ! -L "team/$file" ] || invalid_inputs
done
if [ ! -e "$inputs" ] && [ ! -L "$inputs" ]; then
  mkdir -m 700 "$inputs"
  mkdir -m 755 "$inputs/config"
  for file in $files; do
    cp "team/$file" "$inputs/$file"
    chmod 444 "$inputs/$file"
  done
else
  [ -n "$(find "$inputs" -prune -type d -user "$(id -u)" -perm 0700 -print)" ] || invalid_inputs
  [ ! -L "$inputs/config" ] || invalid_inputs
  for file in $files; do
    [ -f "$inputs/$file" ] && [ ! -L "$inputs/$file" ] || invalid_inputs
    cmp -s "team/$file" "$inputs/$file" || invalid_inputs
  done
fi

if ! docker image inspect "$image" >/dev/null 2>&1; then
  docker compose build colony
fi
if [ "${1:-}" = --prepare ]; then
  echo "Prepared $image"
  exit 0
fi
case "${1:-}" in
  --upgrade)
    backup=$(docker volume create --label org.rkat.forge.backup=__SLUG__)
    echo "Keep this private recovery volume with the previous export: $backup"
    docker compose run --rm -T -v "$backup:/srv/colony/recovery" colony upgrade ;;
  --start) ;;
  --stdin) docker compose run --rm -T colony setup --stdin ;;
  "") docker compose run --rm colony setup ;;
esac
docker compose run --rm -T colony --doctor
if ! docker compose up --no-build --wait --wait-timeout 300 colony; then
  docker compose stop colony
  echo 'Startup failed. Check docker compose logs colony. All volumes are preserved.' >&2
  exit 1
fi
echo 'Open http://127.0.0.1:__PORT__/console/ on the Docker host and sign in as forge-operator.'
