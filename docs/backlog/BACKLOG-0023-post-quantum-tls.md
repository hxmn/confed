# BACKLOG-0023: Post quantum tls

Area: Release and distribution.

TLS: rustls deprecates its ring provider (0.23.48) for lacking post-quantum key exchange.
Moving to aws-lc-rs changes the C build of the musl and Windows targets and adds the
OpenSSL licence to what `deny.toml` must allow; try it with a manual run of the release
workflow (`confed-api/src/http.rs` `tls_config`).
