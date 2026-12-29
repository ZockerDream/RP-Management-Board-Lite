FROM rust:1.100-alpine AS build
RUN apk add --no-cache musl-dev brotli
WORKDIR /src
# Erst nur die Abhängigkeiten bauen, damit Code-Änderungen schnell gehen
COPY Cargo.toml Cargo.lock ./
RUN mkdir src && echo 'fn main() {}' > src/main.rs && cargo build --release --locked && rm -r src
COPY src ./src
COPY migrations ./migrations
RUN touch src/main.rs && cargo build --release --locked
# Statische Dateien einmal beim Bauen komprimieren statt bei jeder Anfrage
COPY web ./web
RUN find web -type f \( -name '*.html' -o -name '*.css' -o -name '*.js' \) -exec brotli -k {} \; -exec gzip -k -9 {} \;

FROM alpine:3.22
COPY --from=build /src/target/release/rp-board-lite /usr/local/bin/rp-board-lite
COPY --from=build /src/web /app/web
ENV STATIC_DIR=/app/web
RUN mkdir -p /data/uploads && chown -R 1000:1000 /data
ENV UPLOAD_DIR=/data/uploads
USER 1000:1000
EXPOSE 3000
CMD ["rp-board-lite"]
