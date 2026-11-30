#!/usr/bin/env bash
# Complete workspace coverage without one monolithic runtime unit-test executable.
set -euo pipefail

case "${1:?expected a Linux test shard}" in
  workspace)
    cargo build --release --locked --workspace --exclude infinity-space-sim --all-targets
    cargo test --release --locked --workspace --exclude infinity-space-sim
    cargo test --release --locked -p infinity-space-sim --doc --no-default-features
    exit 0
    ;;
  combat-effects)
    features=tests-combat,tests-effects
    ;;
  ships-space-runtime)
    # Dungeon consumers also require the ships/combat conjunction.
    features=tests-ships,tests-space,tests-runtime,tests-combat
    ;;
  storage-economy-inv-skills-sde)
    features=tests-storage,tests-economy,tests-inventory,tests-skills,tests-sde
    ;;
  lua-services-slash-social-content-gw)
    features=tests-lua,tests-services,tests-slash,tests-social,tests-content,tests-gateway
    ;;
  *)
    printf 'Unknown Linux test shard: %s\n' "$1" >&2
    exit 2
    ;;
esac

cargo test --release --locked -p infinity-space-sim --lib --bins --tests --no-default-features --features "$features"
