#!/bin/sh
# Run from the extracted project on the Docker host.
set -eu
cd -P "$(dirname "$0")"
image='__IMAGE__'
case "${1:-}" in
  ""|--prepare|--stdin|--start|--upgrade) ;;
  *) echo 'Usage: sh deploy.sh [--prepare | --stdin | --start | --upgrade]' >&2; exit 2 ;;
esac
docker compose version >/dev/null
docker compose config --quiet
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
