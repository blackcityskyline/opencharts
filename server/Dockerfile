# Release image for `ocd`.
#
# The binary is compiled in CI (`.github/workflows/server-image.yml`) because the
# deployment host never builds (docs/BACKEND.md → Constraints). This file only
# assembles the result, so it stays valid on any Docker host.
#
# Build context is the repository root:
#   docker build -f server/Dockerfile -t ocd .

# Alpine, not `scratch`: experiment records (56.8) and the backup of them need
# the `git` binary and `tar`. The `ocd` binary itself is static musl, so the
# base adds those tools and nothing the server links against.
FROM alpine:3
RUN apk add --no-cache ca-certificates git tar
COPY server/target/x86_64-unknown-linux-musl/release/ocd /ocd

# rustls reads SSL_CERT_FILE; the runtime also runs `git` as the record writer.
ENV OCD_BIND=0.0.0.0:8787 \
    OCD_DB=/data/ocd.sqlite \
    SSL_CERT_FILE=/etc/ssl/certs/ca-certificates.crt

EXPOSE 8787
ENTRYPOINT ["/ocd"]
