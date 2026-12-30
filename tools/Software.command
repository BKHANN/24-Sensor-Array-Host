#!/bin/sh
set -eu
cd "$(dirname "$0")"
exec /usr/bin/open -n "$PWD/Serial24.app" --args --software
