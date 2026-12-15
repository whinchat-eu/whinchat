#!/bin/sh
# Point git at the versioned hooks in .githooks (local, uncommitted git config).
set -eu
cd "$(git rev-parse --show-toplevel)"
git config core.hooksPath .githooks
echo "core.hooksPath set to .githooks"
