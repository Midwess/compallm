#!/bin/sh
set -eu

chown 10001:10001 /data
exec su-exec 10001:10001 /etc/rustfs/entrypoint.sh "$@"
