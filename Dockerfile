# SPDX-License-Identifier: MIT
# Two images from one build:
#   docker build -t ogari .                          default: static binary in an empty image
#   docker build --target ffmpeg -t ogari:ffmpeg .   + ffmpeg (alpine): thumbnails for video,
#                                                    AVIF, HEIC/HEIF and TIFF
# Builds for the platform it runs on (alpine's native target is musl, linked statically),
# so multi-arch images are built natively per architecture, not cross-compiled.

FROM rust:1-alpine AS build
RUN apk add --no-cache musl-dev
WORKDIR /src
COPY Cargo.toml Cargo.lock ./
COPY src ./src
COPY migrations ./migrations
COPY web ./web
RUN cargo build --release --locked \
 && cp target/release/ogari /ogari \
 && mkdir -p /data-skel/tmp

# Variant with ffmpeg. Same binary, same user, same layout; ffmpeg runs only to extract
# one frame per thumbnail (60 s timeout).
FROM alpine:3.22 AS ffmpeg
RUN apk add --no-cache ffmpeg
COPY --from=build /ogari /ogari
COPY --from=build --chown=1000:1000 /data-skel /data
USER 1000:1000
ENV OGARI_DATA_DIR=/data \
    OGARI_FFMPEG_PATH=/usr/bin/ffmpeg
VOLUME ["/data"]
EXPOSE 4567 4568
HEALTHCHECK --interval=30s --timeout=6s --retries=3 CMD ["/ogari", "healthcheck"]
ENTRYPOINT ["/ogari"]
CMD ["serve"]

# Default image (last stage, so a plain `docker build` produces it).
FROM scratch AS default
COPY --from=build /ogari /ogari
COPY --from=build --chown=1000:1000 /data-skel /data
USER 1000:1000
ENV OGARI_DATA_DIR=/data
VOLUME ["/data"]
EXPOSE 4567 4568
HEALTHCHECK --interval=30s --timeout=6s --retries=3 CMD ["/ogari", "healthcheck"]
ENTRYPOINT ["/ogari"]
CMD ["serve"]
