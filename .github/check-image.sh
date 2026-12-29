#!/bin/sh
# Starts the image the way the README recommends and checks that the page answers and ffprobe runs.
set -eu
docker run --rm --entrypoint /ffprobe "$1" -version | head -1
docker run -d --name check --read-only --cap-drop=ALL --security-opt=no-new-privileges --tmpfs /config:uid=99,gid=100 -p 7979:7979 "$1" >/dev/null
trap 'docker logs check; docker rm -f check >/dev/null' EXIT
for _ in 1 2 3 4 5 6 7 8 9 10; do
  if curl -fsS http://127.0.0.1:7979/ | grep -q Ransackarr; then echo "The image works on $(uname -m)"; exit 0; fi
  sleep 1
done
echo "The page does not answer"; exit 1
