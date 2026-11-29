FROM docker.io/rustfs/rustfs:1.0.5 AS rustfs
USER root
RUN apk add --no-cache su-exec
COPY --chmod=755 rustfs-entrypoint.sh /usr/local/bin/compallm-rustfs
ENTRYPOINT ["/usr/local/bin/compallm-rustfs"]
CMD ["rustfs"]

FROM docker.io/midwesshub/defuse-broker:latest AS defuse-release

FROM docker.io/library/debian:bookworm-slim AS defuse
RUN apt-get update \
    && apt-get install -y --no-install-recommends ca-certificates curl iproute2 libstdc++6 util-linux \
    && rm -rf /var/lib/apt/lists/*
COPY --from=defuse-release /usr/local/bin/defuse-broker /usr/local/bin/defuse-broker
COPY --from=defuse-release /usr/local/lib/libjemalloc.so.2 /usr/local/lib/libjemalloc.so.2
COPY --chmod=755 defuse-entrypoint.sh /usr/local/bin/compallm-defuse
ENV HOME=/home/nonroot
ENV MALLOC_CONF=narenas:4,background_thread:true,dirty_decay_ms:500,muzzy_decay_ms:0,tcache_max:1024
ENTRYPOINT ["/usr/local/bin/compallm-defuse"]
