FROM golang:1.22-bookworm AS build
WORKDIR /src
COPY . .
RUN CGO_ENABLED=0 go build -o /api .
FROM debian:bookworm-slim
COPY --from=build /api /api
USER nobody
CMD ["/api"]
