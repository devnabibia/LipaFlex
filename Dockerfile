# Build the instalment engine.
FROM rust:1-bookworm AS engine-build
WORKDIR /src/engine
COPY engine/Cargo.toml engine/Cargo.lock ./
COPY engine/src ./src
RUN cargo build --release --locked

# Build the Go API.
FROM golang:1.22-bookworm AS api-build
WORKDIR /src/api
COPY api/go.mod api/go.sum ./
RUN go mod download
COPY api/ ./
RUN CGO_ENABLED=0 go build -trimpath -ldflags="-s -w" -o /out/lipaflex-api .

# Run both processes in one Render web service.
FROM debian:bookworm-slim
RUN apt-get update && apt-get install -y --no-install-recommends ca-certificates tzdata && rm -rf /var/lib/apt/lists/*
COPY --from=engine-build /src/engine/target/release/engine /usr/local/bin/lipaflex-engine
COPY --from=api-build /out/lipaflex-api /usr/local/bin/lipaflex-api
COPY deploy/start-container.sh /usr/local/bin/start-container
RUN chmod 0555 /usr/local/bin/start-container /usr/local/bin/lipaflex-api /usr/local/bin/lipaflex-engine
USER 65532:65532
EXPOSE 8080
ENTRYPOINT ["/usr/local/bin/start-container"]
