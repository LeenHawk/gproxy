# gproxy-tls

Serves HTTPS with a certificate of Let's Encrypt for domains and public IP addresses,
and renews it without a restart. It can also load a certificate from files. It knows nothing of the gateway. The
[CLI](../cli/README.md#https) describes the settings and uses it with the feature `tls`.

- `Settings::check` validates the names. `Settings::url` is the address of the first one.
- `Tls::open` loads `tls.json` from the data directory and binds the port for the HTTP
  challenge if that is needed.
- `Tls::wrap` returns the function that turns a TCP listener into one for `axum::serve`.
- `Tls::run` requests and renews the certificate, or watches the files. It ends only if the listener for the
  HTTP challenge fails.

Domains are validated over HTTP-01, TLS-ALPN-01 or DNS-01, the last with Cloudflare or a
command. IP addresses use one of the first two.
