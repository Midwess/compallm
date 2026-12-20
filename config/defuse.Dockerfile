FROM docker.io/library/rust:1.100-bookworm AS build
RUN apt-get update && apt-get install -y --no-install-recommends cmake
WORKDIR /build
COPY Cargo.toml Cargo.lock ./
COPY crates/ crates/
ENV CARGO_PROFILE_DEV_DEBUG=0
RUN cargo build --locked -j 3 -p defuse-broker --bin defuse-broker

FROM docker.io/library/debian:bookworm-slim
RUN apt-get update \
    && apt-get install -y --no-install-recommends ca-certificates curl iproute2 libstdc++6 util-linux openssl \
    && rm -rf /var/lib/apt/lists/*
COPY --from=build /build/target/debug/defuse-broker /usr/local/bin/defuse-broker
ENV HOME=/home/nonroot
ENTRYPOINT ["/bin/sh", "/defuse-entrypoint.sh"]
