FROM ghcr.io/astral-sh/uv:alpine AS uv

FROM python:3.12-alpine AS builder

COPY --from=uv /usr/local/bin/uv /usr/local/bin/uvx /bin/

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

COPY services/api/pyproject.toml services/api/uv.lock ./

RUN uv sync --frozen --no-dev --no-install-project

COPY services/api/src ./src
COPY services/api/alembic.ini ./alembic.ini

RUN uv sync --frozen --no-dev

FROM python:3.12-alpine AS runtime

RUN apk add --no-cache openssl

ENV PATH="/app/.venv/bin:$PATH" \
    PYTHONPATH="/app/src" \
    PYTHONDONTWRITEBYTECODE=1 \
    PYTHONUNBUFFERED=1 \
    ELEMENTAL_API_DISABLE_DOCS=1

WORKDIR /app

COPY --from=builder /app/.venv /app/.venv
COPY --from=builder /app/src /app/src
COPY --from=builder /app/alembic.ini /app/alembic.ini

EXPOSE 8000

CMD ["uvicorn", "elemental_api.main:app", "--host", "0.0.0.0", "--port", "8000"]
