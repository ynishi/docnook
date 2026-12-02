# Builds an image with `docnook-server` only, running as a non-root user.
#
# No secret, token table or bucket name goes into the image: the store, the
# credentials and the path of the token table come from the environment of the
# container, and the token table is a file mounted at run time.
#
# The build context is limited by .dockerignore to what the build reads.

FROM rust:1-bookworm AS build
WORKDIR /src
# Copied first only so the toolchain layer is cached apart from the sources.
COPY rust-toolchain.toml ./
# With no argument, rustup installs the toolchain rust-toolchain.toml names.
RUN rustup toolchain install
# .dockerignore decides what is copied.
COPY . .
RUN cargo build --release --locked -p docnook-server

FROM debian:bookworm-slim
RUN apt-get update \
    && apt-get install -y --no-install-recommends ca-certificates \
    && rm -rf /var/lib/apt/lists/* \
    && useradd --uid 10001 --no-create-home --shell /usr/sbin/nologin docnook
COPY --from=build /src/target/release/docnook-server /usr/local/bin/docnook-server
USER 10001
# PORT is the one place the port is written.
ARG PORT=8080
ENV DOCNOOK_BIND=0.0.0.0:${PORT}
EXPOSE ${PORT}
CMD ["docnook-server"]
