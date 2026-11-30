#!/usr/bin/env bash
# Ephemeral Linux CI runners: reserve swap without consuming the build's disk floor.
set -euo pipefail

swap_gib=12
reserve_gib=8
for directory in /mnt /; do
  [[ -d "$directory" ]] || continue
  available_kib=$(df -Pk "$directory" | awk 'NR == 2 { print $4 }')
  if (( available_kib < (swap_gib + reserve_gib) * 1024 * 1024 )); then
    continue
  fi
  swap_file=$(sudo mktemp "${directory%/}/infinity-ci-swap.XXXXXX")
  sudo chmod 600 "$swap_file"
  sudo fallocate -l "${swap_gib}G" "$swap_file"
  sudo mkswap "$swap_file"
  sudo swapon "$swap_file"
  free -h
  exit 0
done

echo "::warning::Insufficient disk for ${swap_gib} GiB swap plus ${reserve_gib} GiB build reserve; continuing with the bounded test profile."
