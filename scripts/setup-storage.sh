#!/usr/bin/env bash
set -euo pipefail
cd "$(dirname "$0")/.."
storage_project="${STORAGE_COMPOSE_PROJECT:-cosin}"

mocker compose up --project-name "$storage_project" -d s3

storage_ready=false
for attempt in {1..60}; do
  if curl --silent --fail --max-time 2 http://127.0.0.1:9000/health >/dev/null; then
    storage_ready=true
    break
  fi
  sleep 1
done
if [[ "$storage_ready" != true ]]; then
  mocker compose logs --project-name "$storage_project" s3
  exit 1
fi
cargo run -p compallm-api -- storage setup
sh scripts/setup-defuse-storage.sh
