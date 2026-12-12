#!/bin/sh
# Writes target/THIRD-PARTY-LICENSES.txt with the licenses of the Rust crates
# and npm packages compiled into the release builds. Needs cargo-about and
# app/ui/node_modules.
#
#   sh scripts/licenses.sh
set -eu
cd "$(dirname "$0")/.."
out=target/THIRD-PARTY-LICENSES.txt
mkdir -p target

# SQLCipher is compiled into the macOS build from the C sources bundled with
# libsqlite3-sys, so its notice is not among the crate licenses.
sqlcipher=$(cargo metadata --format-version 1 --filter-platform aarch64-apple-darwin | node -e '
  const meta = JSON.parse(require("fs").readFileSync(0, "utf8"))
  const p = meta.packages.find((p) => p.name === "libsqlite3-sys")
  console.log(require("path").join(require("path").dirname(p.manifest_path), "sqlcipher", "LICENSE"))
')

{
  echo "yoji includes the following third-party software."
  echo
  echo "------------------------------------------------------------------------"
  echo "SQLCipher (macOS)"
  echo
  cat "$sqlcipher"
  echo
  cargo about generate --workspace --config scripts/about.toml scripts/about.hbs
  (cd app/ui && node scripts/licenses.mjs)
} > $out
echo $out
