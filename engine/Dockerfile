FROM rust:1-slim-bookworm AS build
WORKDIR /src
COPY . .
RUN cargo build --release --locked
FROM debian:bookworm-slim
COPY --from=build /src/target/release/engine /engine
USER nobody
CMD ["/engine"]
