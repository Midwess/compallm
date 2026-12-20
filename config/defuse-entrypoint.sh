#!/bin/sh
set -eu

mkdir -p /home/nonroot/defuse
chown 65532:65532 /home/nonroot /home/nonroot/defuse
if [ -z "${DEFUSE_S3_ENDPOINT:-}" ]; then
  if getent ahostsv4 rustfs.localhost >/dev/null 2>&1; then
    DEFUSE_S3_ENDPOINT=http://rustfs.localhost:9000
  else
    gateway=$(ip -4 route show default | awk 'NR == 1 {print $3}')
    test -n "$gateway"
    DEFUSE_S3_ENDPOINT="http://$gateway:9000"
  fi
fi
export DEFUSE_S3_ENDPOINT
address=$(ip -4 route get 1.1.1.1 | awk '{for (i=1; i<NF; i++) if ($i=="src") print $(i+1)}')
test -n "$address"
export DEFUSE_REPLICA_URL="http://$address:7200"
curl -fsS --max-time 2 --retry 15 --retry-all-errors --retry-max-time 45 \
  "$DEFUSE_S3_ENDPOINT/health" >/dev/null
S3_ENDPOINT="$DEFUSE_S3_ENDPOINT" S3_ACCESS_KEY="${AWS_ACCESS_KEY_ID:-admin}" \
  S3_SECRET_KEY="${AWS_SECRET_ACCESS_KEY:-shhshhshh}" sh /setup-defuse-storage.sh
exec setpriv --reuid=65532 --regid=65532 --clear-groups \
  /usr/local/bin/defuse-broker --config /etc/defuse/compallm.toml
