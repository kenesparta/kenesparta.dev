#!/usr/bin/env bash
set -euo pipefail
# Format, lint, types, tests and the lockfile. The recipe is in the Makefile.
exec make check
