#!/bin/sh
# Bundles the paper world into the one file the site loads. Needs Node; nothing is installed in the repo.
cd "$(dirname "$0")" || exit 1
npx --yes esbuild@0.28.2 main.js --bundle --minify --target=es2021 --format=iife \
  --banner:js='/* Coocoo paper world, MIT. Source: website/world, built with website/world/build.sh */' \
  --outfile=../public/assets/js/world.js
