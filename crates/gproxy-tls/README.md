# gproxy-tls

Serves HTTPS with a certificate of Let's Encrypt for domains and public IP addresses,
and renews it without a restart. It can also use a certificate from files or an upload.
It knows nothing of the gateway. The [CLI](../cli/README.md#https) describes the settings
and uses it with the feature `tls`.

- `Settings::check` validates the names. `Settings::url` is the address of the first one.
- `Storage` keeps the settings, the account and the certificate. The host encrypts them and
  provides the lock that lets one instance ask at a time.
- `Tls::open` uses the settings of the host if they name a certificate, and otherwise those
  in the storage.
- `Tls::wrap` returns the function that turns a TCP listener into one for `axum::serve`. It
  accepts plain HTTP while HTTPS is off or, with settings from the storage, while there is
  no certificate.
- `Tls::run` requests and renews the certificate, or watches the files.
- `Tls::handle` is for management: the state, a change of the settings and another attempt.

Domains are validated over HTTP-01, TLS-ALPN-01 or DNS-01, the last with Cloudflare or a
command. IP addresses use one of the first two.
