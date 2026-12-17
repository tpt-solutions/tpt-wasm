#!/usr/bin/env bash
# SPDX-License-Identifier: MIT OR Apache-2.0
# Copyright (c) 2026 TPT Solutions
#
# Runs the same commands as the CI `check` job, in the same order, so a contributor can
# see what CI will say before pushing. It stops at the first failure.
#
# Usage: scripts/check.sh            the full check, as CI runs it
#        scripts/check.sh --quick    formatting, the policy checks and `cargo check` only

set -euo pipefail

root="$(cd "$(dirname "$0")/.." && pwd)"
cd "$root"

quick=0
[ "${1:-}" = "--quick" ] && quick=1

step() { printf '\n==> %s\n' "$*"; }

step "Unsafe audit"
bash scripts/unsafe-count.sh --quiet

step "Compatibility page is current"
python3 scripts/gen-compat.py --check

step "cargo fmt --check"
cargo fmt --all -- --check

step "cargo check"
cargo check --workspace --all-targets

if [ "$quick" -eq 1 ]; then
  printf '\nQuick check passed. Run without --quick before pushing.\n'
  exit 0
fi

step "cargo clippy"
cargo clippy --workspace --all-targets -- -D warnings

step "cargo test"
cargo test --workspace

step "Native tier: clippy and test"
cargo clippy -p tpt-wasm-runtime --all-targets --features jit -- -D warnings
cargo test -p tpt-wasm-runtime --features jit

printf '\nAll checks passed.\n'
