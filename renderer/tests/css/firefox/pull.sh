#!/bin/sh
# pull.sh: fetches Firefox's picture of every scene from the goldens store
# into icetron-golden's cache, where the `css` test reads them. The test
# checks each picture's pixels against its hash.
set -eu
here=$(cd "$(dirname "$0")" && pwd)
store=${GOLDENS_STORE_URL:-https://goldens.playtron.green}
cache=${ICETRON_GOLDEN_CACHE:-${XDG_CACHE_HOME:-$HOME/.cache}/icetron-golden}/rgba8-sha256
mkdir -p "$cache"
fetched=0
for golden in "$here"/*.golden; do
  hash=$(sed -n 's/^rgba8-sha256:\([0-9a-f]*\) .*/\1/p' "$golden")
  [ -s "$cache/$hash.png" ] && continue
  curl -fsS --retry 3 -o "$cache/$hash.png.part" "$store/rgba8-sha256/$hash.png"
  mv "$cache/$hash.png.part" "$cache/$hash.png"
  fetched=$((fetched + 1))
done
echo "fetched $fetched of $(ls "$here"/*.golden | wc -l) pictures into $cache"
