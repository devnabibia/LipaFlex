# Build the TypeScript frontend.
FROM node:22-bookworm-slim AS web
WORKDIR /src
COPY frontend/package.json frontend/package-lock.json ./
RUN npm ci
COPY frontend/ ./
RUN npm run build

# Build the Rust server.
FROM rust:1-bookworm AS server
WORKDIR /src
COPY server/ ./
RUN cargo build --release --locked

FROM debian:bookworm-slim
RUN apt-get update && apt-get install -y --no-install-recommends ca-certificates && rm -rf /var/lib/apt/lists/*
COPY --from=server /src/target/release/lipaflex /usr/local/bin/lipaflex
COPY --from=web /src/dist /srv/web
ENV STATIC_DIR=/srv/web
USER 65532:65532
EXPOSE 8080
CMD ["lipaflex"]
