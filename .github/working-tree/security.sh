#!/usr/bin/env bash
set -euo pipefail
# Dependency advisories and the publishing safeguards. The recipe is in the Makefile.
exec make security
