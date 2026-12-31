#!/bin/bash
# npm/publish.sh DIR: puts the packages of a release on npm. DIR holds the .tgz files that CI made.
# The builds for each system go first, so that nobody gets a codescope-mcp whose program is not there yet.
set -euo pipefail
dir=$(cd "$1" && pwd)
npm whoami > /dev/null || { echo "Sign in first: npm login"; exit 1; }
version=$(tar -xzOf "$dir"/codescope-mcp-[0-9]*.tgz package/package.json | node -p 'JSON.parse(require("fs").readFileSync(0)).version')
for f in "$dir"/codescope-mcp-{darwin,linux,win32}-*-"$version".tgz "$dir/codescope-mcp-$version.tgz"; do
  name=$(tar -xzOf "$f" package/package.json | node -p 'JSON.parse(require("fs").readFileSync(0)).name')
  if [ "$(npm view "$name@$version" version 2> /dev/null)" = "$version" ]; then echo "$name $version is there already"; continue; fi
  npm publish "$f" --access public
done
npm view codescope-mcp version
