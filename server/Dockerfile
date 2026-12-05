# Release image for `ocd`: a static musl binary on an empty base.
#
# The binary is compiled in CI (`.github/workflows/server-image.yml`) because the
# deployment host never builds (docs/BACKEND.md → Constraints). This file only
# assembles the result, so it stays valid on any Docker host.
#
# Build context is the repository root:
#   docker build -f server/Dockerfile -t ocd .

# CA certificates for outbound TLS (OANDA, Telegram). `scratch` has none.
FROM alpine:3 AS certs
RUN apk add --no-cache ca-certificates

FROM scratch
COPY --from=certs /etc/ssl/certs/ca-certificates.crt /etc/ssl/certs/ca-certificates.crt
COPY server/target/x86_64-unknown-linux-musl/release/ocd /ocd

# rustls reads SSL_CERT_FILE; without it the empty base has no trust anchors.
ENV OCD_BIND=0.0.0.0:8787 \
    OCD_DB=/data/ocd.sqlite \
    SSL_CERT_FILE=/etc/ssl/certs/ca-certificates.crt

EXPOSE 8787
ENTRYPOINT ["/ocd"]
