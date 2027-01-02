FROM docker.io/library/rust:1.100-bookworm AS build
RUN apt-get update && apt-get install -y --no-install-recommends cmake
WORKDIR /build
COPY Cargo.toml Cargo.lock ./
COPY slatedb/ slatedb/
# Only this crate is copied, so drop the other workspace members. Locked versions are kept.
RUN sed -i 's/^members = .*/members = ["slatedb"]/' Cargo.toml
ENV CARGO_PROFILE_DEV_DEBUG=0
RUN cargo build -j 6 -p slatedb-grpc --bin slatedb-grpc

FROM docker.io/library/debian:bookworm-slim
RUN apt-get update \
    && apt-get install -y --no-install-recommends ca-certificates curl \
    && rm -rf /var/lib/apt/lists/*
COPY --from=build /build/target/debug/slatedb-grpc /usr/local/bin/slatedb-grpc
COPY --chmod=755 config/slatedb-entrypoint.sh /usr/local/bin/slatedb-entrypoint
USER 65532:65532
ENTRYPOINT ["/usr/local/bin/slatedb-entrypoint"]
