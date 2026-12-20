FROM docker.io/rustfs/rustfs:1.0.5 AS rustfs
USER root
RUN apk add --no-cache su-exec
COPY --chmod=755 rustfs-entrypoint.sh /usr/local/bin/compallm-rustfs
ENTRYPOINT ["/usr/local/bin/compallm-rustfs"]
CMD ["rustfs"]
