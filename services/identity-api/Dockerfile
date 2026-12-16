# syntax=docker/dockerfile:1.7
# Compilación con cargo-chef para cachear dependencias entre builds de Railway.
FROM rust:1-slim-bookworm AS chef
RUN cargo install cargo-chef --locked
WORKDIR /app

FROM chef AS planner
COPY . .
RUN cargo chef prepare --recipe-path recipe.json

FROM chef AS builder
COPY --from=planner /app/recipe.json recipe.json
RUN cargo chef cook --release --locked --recipe-path recipe.json -p identity-api
COPY . .
RUN cargo build --release --locked -p identity-api

FROM debian:bookworm-slim AS runtime
# Sin apt en la imagen final: los certificados raíz se copian de la etapa de
# compilación (imagen más pequeña y reproducible).
COPY --from=builder /etc/ssl/certs/ca-certificates.crt /etc/ssl/certs/ca-certificates.crt
RUN useradd --system --uid 10001 --no-create-home mh
COPY --from=builder /app/target/release/identity-api /usr/local/bin/identity-api
USER 10001
ENV PORT=8080
EXPOSE 8080
CMD ["identity-api"]
