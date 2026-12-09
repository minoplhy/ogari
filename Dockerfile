# SPDX-License-Identifier: MIT
# Static musl binary in an empty image. Build: docker build -t ogari .
# Other architectures: --build-arg TARGET=aarch64-unknown-linux-musl (needs a matching toolchain).
ARG TARGET=x86_64-unknown-linux-musl

FROM rust:1-alpine AS build
ARG TARGET
RUN apk add --no-cache musl-dev
WORKDIR /src
COPY Cargo.toml Cargo.lock ./
COPY src ./src
COPY migrations ./migrations
COPY web ./web
RUN rustup target add "$TARGET" \
 && cargo build --release --locked --target "$TARGET" \
 && cp "target/$TARGET/release/ogari" /ogari \
 && mkdir -p /data-skel/tmp

FROM scratch
COPY --from=build /ogari /ogari
COPY --from=build --chown=1000:1000 /data-skel /data
USER 1000:1000
ENV OGARI_DATA_DIR=/data
VOLUME ["/data"]
EXPOSE 4567 4568
HEALTHCHECK --interval=30s --timeout=6s --retries=3 CMD ["/ogari", "healthcheck"]
ENTRYPOINT ["/ogari"]
CMD ["serve"]
