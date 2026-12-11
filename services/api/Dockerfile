FROM cgr.dev/chainguard/rust:latest-dev AS builder

WORKDIR /home/nonroot/app

COPY services/api/Cargo.toml services/api/Cargo.lock ./

RUN mkdir -p src && printf 'fn main() {}\n' > src/main.rs

RUN cargo build --release --locked --bin elemental-api

RUN rm -rf src

COPY --chown=nonroot:nonroot services/api/src ./src
COPY services/api/templates ./templates
COPY services/api/static ./static

RUN touch src/main.rs && \
    cargo build --release --locked --bin elemental-api

FROM cgr.dev/chainguard/wolfi-base:latest

ENV ELEMENTAL_API_DISABLE_DOCS=1

USER root

RUN apk add --no-cache su-exec && \
    mkdir -p /data && \
    chown -R 65532:65532 /data

WORKDIR /app

COPY --from=builder /home/nonroot/app/target/release/elemental-api /usr/bin/elemental-api
COPY services/api/static /app/static
COPY --chown=65532:65532 services/api/docker-entrypoint.sh /usr/local/bin/docker-entrypoint.sh
RUN sed -i 's/\r$//' /usr/local/bin/docker-entrypoint.sh && \
    chmod 755 /usr/local/bin/docker-entrypoint.sh

EXPOSE 8000

ENTRYPOINT ["/usr/local/bin/docker-entrypoint.sh"]
