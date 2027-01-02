#!/bin/sh
set -eu

# SlateDB opens the bucket at startup, before `storage setup` has run on a new checkout.
bucket_url="${S3_ENDPOINT%/}/$S3_BUCKET"
empty_sha256=e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855
s3() {
  curl --aws-sigv4 "aws:amz:us-east-1:s3" --user "$S3_ACCESS_KEY:$S3_SECRET_KEY" \
    --header "x-amz-content-sha256: $empty_sha256" \
    --silent --show-error --max-time 15 "$@"
}

status=$(s3 --head --output /dev/null --write-out '%{http_code}' "$bucket_url")
case "$status" in
  200) ;;
  404) s3 --fail-with-body --request PUT "$bucket_url" ;;
  *)
    printf 'Bucket check for %s returned HTTP %s\n' "$S3_BUCKET" "$status" >&2
    exit 1
    ;;
esac

# Any HTTP response means the Vanguard admin is accepting connections.
curl --silent --show-error --output /dev/null --max-time 2 \
  --retry 30 --retry-delay 1 --retry-all-errors --retry-max-time 45 "$VANGUARD_ADMIN_URL"
exec /usr/local/bin/slatedb-grpc
