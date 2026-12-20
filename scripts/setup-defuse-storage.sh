#!/bin/sh
set -eu

endpoint="${S3_ENDPOINT:-http://127.0.0.1:9000}"
bucket_url="${endpoint%/}/defuse"
empty_sha256=e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855
s3() {
  curl --aws-sigv4 "aws:amz:us-east-1:s3" \
    --user "${S3_ACCESS_KEY:-admin}:${S3_SECRET_KEY:-shhshhshh}" \
    --silent --show-error --max-time 15 "$@"
}

status=$(s3 --head --header "x-amz-content-sha256: $empty_sha256" \
  --output /dev/null --write-out '%{http_code}' "$bucket_url")
case "$status" in
  200) ;;
  404)
    s3 --fail-with-body --request PUT --header "x-amz-content-sha256: $empty_sha256" "$bucket_url"
    ;;
  *)
    printf 'RustFS bucket check for defuse returned HTTP %s\n' "$status" >&2
    exit 1
    ;;
esac

cors=$(cat <<'XML'
<CORSConfiguration xmlns="http://s3.amazonaws.com/doc/2006-03-01/">
  <CORSRule>
    <AllowedOrigin>http://localhost:8080</AllowedOrigin>
    <AllowedOrigin>http://127.0.0.1:8080</AllowedOrigin>
    <AllowedOrigin>http://localhost:8090</AllowedOrigin>
    <AllowedOrigin>http://127.0.0.1:8090</AllowedOrigin>
    <AllowedMethod>GET</AllowedMethod>
    <AllowedMethod>HEAD</AllowedMethod>
    <AllowedMethod>PUT</AllowedMethod>
    <AllowedHeader>*</AllowedHeader>
    <ExposeHeader>ETag</ExposeHeader>
    <ExposeHeader>Content-Range</ExposeHeader>
    <ExposeHeader>Content-Length</ExposeHeader>
    <MaxAgeSeconds>600</MaxAgeSeconds>
  </CORSRule>
</CORSConfiguration>
XML
)
cors_sha256=$(printf '%s' "$cors" | openssl dgst -sha256 | awk '{print $NF}')
s3 --fail-with-body --request PUT --header 'Content-Type: application/xml' \
  --header "x-amz-content-sha256: $cors_sha256" --data-binary "$cors" "$bucket_url?cors="
