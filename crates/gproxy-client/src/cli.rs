//! Native CLI transports shared by the channels and the connection profile
//! catalogue. Request headers and representation decoders belong to channels.
//! Measurements are of first handshakes, without session resumption.
use crate::{Alpn, Backend, ConnectionConfig, EmulationConfig, Fingerprint, TlsVersion};
#[cfg(all(feature = "wreq", not(target_arch = "wasm32")))]
use gproxy_protocol::{
    HttpBody, WireResponse,
    capability::{CapabilityError, CapabilityFuture, UpstreamConnection},
};

fn http1() -> Fingerprint {
    Fingerprint {
        alpn: vec![Alpn::Http1],
        min_tls: Some(TlsVersion::Tls12),
        max_tls: Some(TlsVersion::Tls13),
        grease: Some(false),
        preserve_tls13_cipher_list: Some(true),
        session_ticket: Some(true),
        psk_dhe_ke: Some(true),
        ..Default::default()
    }
}

fn wreq(fingerprint: Fingerprint) -> ConnectionConfig {
    ConnectionConfig {
        backend: Backend::Wreq,
        emulation: Some(EmulationConfig::Custom(fingerprint)),
        ..Default::default()
    }
}

pub fn claude() -> ConnectionConfig {
    profile(CliProfile::Claude)
}

/// AGY 1.6.4 Code Assist, Linux amd64. The workspace
/// BoringSSL fork also provides Go's hybrid groups and cipher ordering.
pub fn antigravity() -> ConnectionConfig {
    wreq(Fingerprint {
        ech_grease: Some(true),
        cipher_list: Some(
            concat!(
                "ECDHE-ECDSA-AES128-GCM-SHA256:ECDHE-RSA-AES128-GCM-SHA256:",
                "ECDHE-ECDSA-AES256-GCM-SHA384:ECDHE-RSA-AES256-GCM-SHA384:",
                "ECDHE-ECDSA-CHACHA20-POLY1305:ECDHE-RSA-CHACHA20-POLY1305:",
                "ECDHE-ECDSA-AES128-SHA:ECDHE-RSA-AES128-SHA:",
                "ECDHE-ECDSA-AES256-SHA:ECDHE-RSA-AES256-SHA:",
                "TLS_AES_128_GCM_SHA256:TLS_AES_256_GCM_SHA384:TLS_CHACHA20_POLY1305_SHA256"
            )
            .into(),
        ),
        curves_list: Some(
            "X25519MLKEM768:SecP256r1MLKEM768:SecP384r1MLKEM1024:P-384:P-521:X25519:P-256".into(),
        ),
        sigalgs_list: Some(
            concat!(
                "mldsa44:mldsa65:mldsa87:",
                "rsa_pss_rsae_sha256:ecdsa_secp256r1_sha256:ed25519:",
                "rsa_pss_rsae_sha384:rsa_pss_rsae_sha512:rsa_pkcs1_sha256:",
                "rsa_pkcs1_sha384:rsa_pkcs1_sha512:ecdsa_secp384r1_sha384:",
                "ecdsa_secp521r1_sha512"
            )
            .into(),
        ),
        extension_permutation: Some(vec![0, 11, 65281, 23, 18, 65037, 5, 10, 13, 16, 43, 51]),
        ocsp_stapling: Some(true),
        signed_cert_timestamps: Some(true),
        session_ticket: Some(false),
        psk_dhe_ke: Some(false),
        ..http1()
    })
}

/// Factory Droid 1.38.0 and OpenCode (Zen, Go and Google AI Plan).
pub fn droid_opencode() -> ConnectionConfig {
    bun(false)
}

/// Cline 3.0.51 uses a different group list and ECH GREASE.
pub fn cline() -> ConnectionConfig {
    bun(true)
}

fn bun(cline: bool) -> ConnectionConfig {
    let mut extensions = vec![0, 23, 65281, 10, 11, 35, 16, 5, 13, 18, 51, 45, 43];
    let (groups, signatures) = if cline {
        extensions.insert(1, 65037);
        ("X25519:P-256:P-384", "rsa_pkcs1_sha1")
    } else {
        (
            "X25519MLKEM768:X25519:P-256:P-384",
            "ed25519:ecdsa_secp521r1_sha512:rsa_pkcs1_sha1",
        )
    };
    wreq(Fingerprint {
        cipher_list: Some(concat!(
            "TLS_AES_128_GCM_SHA256:TLS_AES_256_GCM_SHA384:TLS_CHACHA20_POLY1305_SHA256:",
            "ECDHE-ECDSA-AES128-GCM-SHA256:ECDHE-RSA-AES128-GCM-SHA256:",
            "ECDHE-ECDSA-AES256-GCM-SHA384:ECDHE-RSA-AES256-GCM-SHA384:",
            "ECDHE-ECDSA-CHACHA20-POLY1305:ECDHE-RSA-CHACHA20-POLY1305:",
            "ECDHE-ECDSA-AES128-SHA:ECDHE-RSA-AES128-SHA:ECDHE-ECDSA-AES256-SHA:ECDHE-RSA-AES256-SHA:",
            "AES128-GCM-SHA256:AES256-GCM-SHA384:AES128-SHA:AES256-SHA"
        ).into()),
        curves_list: Some(groups.into()),
        sigalgs_list: Some(format!(
            "ecdsa_secp256r1_sha256:rsa_pss_rsae_sha256:rsa_pkcs1_sha256:\
             ecdsa_secp384r1_sha384:rsa_pss_rsae_sha384:rsa_pkcs1_sha384:\
             rsa_pss_rsae_sha512:rsa_pkcs1_sha512:{signatures}"
        )),
        extension_permutation: Some(extensions),
        ech_grease: Some(cline),
        signed_cert_timestamps: Some(true),
        ocsp_stapling: Some(true),
        ..http1()
    })
}

pub fn devin_grok() -> ConnectionConfig {
    profile(CliProfile::DevinGrok)
}

/// Match the two Codex transports with separate wreq profiles.
pub fn codex() -> ConnectionConfig {
    ConnectionConfig {
        redirect_max_hops: 10,
        ..profile(CliProfile::Codex)
    }
}

pub fn kiro() -> ConnectionConfig {
    profile(CliProfile::Kiro)
}

pub fn copilot() -> ConnectionConfig {
    profile(CliProfile::Copilot)
}

fn profile(profile: CliProfile) -> ConnectionConfig {
    ConnectionConfig {
        emulation: Some(EmulationConfig::Cli { profile }),
        ..Default::default()
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CliProfile {
    Claude,
    Codex,
    Kiro,
    Copilot,
    DevinGrok,
    Gemini,
    CommandCode,
    KimiCode,
}

#[cfg(all(feature = "wreq", not(target_arch = "wasm32")))]
impl CliProfile {
    pub(crate) fn apply(
        self,
        builder: wreq::ClientBuilder,
        websocket: bool,
    ) -> Result<wreq::ClientBuilder, crate::Error> {
        use wreq::tls::TlsOptions;
        match self {
            Self::Claude => {
                return claude_fingerprint(!websocket).apply(builder, TlsOptions::builder());
            }
            Self::Gemini => return node(builder, &[]),
            Self::CommandCode => return node(builder, &[Alpn::Http1, Alpn::Http2]),
            Self::KimiCode => return node(builder, &[Alpn::Http1]),
            Self::Copilot => return openssl(builder, &[Alpn::Http1], true),
            _ => {}
        }
        let mut tls = TlsOptions::builder();
        if self == Self::Codex && !websocket {
            return openssl(builder, &[], false);
        }

        // rustls randomizes the extension order and signals secure renegotiation
        // with a cipher suite value.
        tls = tls.permute_extensions(true).renegotiation_scsv(true);
        let mut sigs = String::from(concat!(
            "ecdsa_secp384r1_sha384:ecdsa_secp256r1_sha256:ecdsa_secp521r1_sha512:",
            "ed25519:rsa_pss_rsae_sha512:rsa_pss_rsae_sha384:rsa_pss_rsae_sha256:",
            "rsa_pkcs1_sha512:rsa_pkcs1_sha384:rsa_pkcs1_sha256"
        ));
        if matches!(self, Self::Codex | Self::Kiro) {
            sigs.push_str(":mldsa44:mldsa65:mldsa87");
        }
        Fingerprint {
            alpn: match self {
                Self::DevinGrok => vec![Alpn::Http2, Alpn::Http1],
                _ => vec![],
            },
            disable_alpn: Some(matches!(self, Self::Codex | Self::Kiro)),
            ocsp_stapling: Some(true),
            curves_list: Some("X25519MLKEM768:X25519:P-256:P-384".into()),
            sigalgs_list: Some(sigs),
            cipher_list: Some(
                concat!(
                    "TLS_AES_256_GCM_SHA384:TLS_AES_128_GCM_SHA256:TLS_CHACHA20_POLY1305_SHA256:",
                    "ECDHE-ECDSA-AES256-GCM-SHA384:ECDHE-ECDSA-AES128-GCM-SHA256:",
                    "ECDHE-ECDSA-CHACHA20-POLY1305:ECDHE-RSA-AES256-GCM-SHA384:",
                    "ECDHE-RSA-AES128-GCM-SHA256:ECDHE-RSA-CHACHA20-POLY1305"
                )
                .into(),
            ),
            ..http1()
        }
        .apply(builder, tls)
    }
}

/// Gemini CLI 0.58.0 and WorkBuddy on Node 22 omit ALPN.
pub fn gemini() -> ConnectionConfig {
    profile(CliProfile::Gemini)
}

/// Command Code 1.88.2 and OpenClaw 2026.12.1 advertise HTTP/1.1 first.
pub fn command_openclaw() -> ConnectionConfig {
    profile(CliProfile::CommandCode)
}

pub fn kimi_code() -> ConnectionConfig {
    profile(CliProfile::KimiCode)
}

/// Codex 0.180.0 HTTP and Copilot CLI 1.0.129 use OpenSSL's defaults on Linux. Only
/// Copilot's build can decompress certificates.
#[cfg(all(feature = "wreq", target_os = "linux"))]
fn openssl(
    builder: wreq::ClientBuilder,
    alpn: &[Alpn],
    certificate_compression: bool,
) -> Result<wreq::ClientBuilder, crate::Error> {
    use wreq::tls::{TlsBackend, TlsOptions};

    let mut tls = TlsOptions::builder();
    if !certificate_compression {
        tls = tls.certificate_compressors(vec![]);
    }
    Fingerprint {
        alpn: alpn.to_vec(),
        disable_alpn: Some(alpn.is_empty()),
        min_tls: Some(TlsVersion::Tls12),
        max_tls: Some(TlsVersion::Tls13),
        ..Default::default()
    }
    .apply(builder.tls_backend(TlsBackend::OpenSsl), tls)
}

#[cfg(all(
    feature = "wreq",
    not(any(target_os = "linux", target_arch = "wasm32"))
))]
fn openssl(
    builder: wreq::ClientBuilder,
    alpn: &[Alpn],
    _certificate_compression: bool,
) -> Result<wreq::ClientBuilder, crate::Error> {
    Fingerprint {
        cipher_list: Some(
            concat!(
                "TLS_AES_256_GCM_SHA384:TLS_CHACHA20_POLY1305_SHA256:TLS_AES_128_GCM_SHA256:",
                "ECDHE-ECDSA-AES256-GCM-SHA384:ECDHE-RSA-AES256-GCM-SHA384:DHE-RSA-AES256-GCM-SHA384:",
                "ECDHE-ECDSA-CHACHA20-POLY1305:ECDHE-RSA-CHACHA20-POLY1305:",
                "ECDHE-ECDSA-AES128-GCM-SHA256:ECDHE-RSA-AES128-GCM-SHA256:DHE-RSA-AES128-GCM-SHA256:",
                "ECDHE-ECDSA-AES256-SHA384:ECDHE-RSA-AES256-SHA384:DHE-RSA-AES256-SHA256:",
                "ECDHE-ECDSA-AES128-SHA256:ECDHE-RSA-AES128-SHA256:DHE-RSA-AES128-SHA256:",
                "ECDHE-ECDSA-AES256-SHA:ECDHE-RSA-AES256-SHA:DHE-RSA-AES256-SHA:",
                "ECDHE-ECDSA-AES128-SHA:ECDHE-RSA-AES128-SHA:DHE-RSA-AES128-SHA:",
                "AES256-GCM-SHA384:AES128-GCM-SHA256:AES256-SHA256:AES128-SHA256:AES256-SHA:AES128-SHA"
            )
            .into(),
        ),
        ..openssl_profile(alpn)
    }
    .apply(builder, wreq::tls::TlsOptions::builder())
}

#[cfg(all(feature = "wreq", target_os = "linux"))]
fn node(builder: wreq::ClientBuilder, alpn: &[Alpn]) -> Result<wreq::ClientBuilder, crate::Error> {
    use wreq::tls::{TlsBackend, TlsOptions};

    // Node's DEFAULT_CIPHERS, omitting two names OpenSSL silently ignores.
    // An empty compressor list suppresses extension 27 on OpenSSL 3.2+.
    let tls = TlsOptions::builder()
        .certificate_compressors(vec![])
        .pre_shared_key(true)
        .cipher_list(concat!(
            "TLS_AES_256_GCM_SHA384:TLS_CHACHA20_POLY1305_SHA256:TLS_AES_128_GCM_SHA256:",
            "ECDHE-RSA-AES128-GCM-SHA256:ECDHE-ECDSA-AES128-GCM-SHA256:",
            "ECDHE-RSA-AES256-GCM-SHA384:ECDHE-ECDSA-AES256-GCM-SHA384:DHE-RSA-AES128-GCM-SHA256:",
            "ECDHE-RSA-AES128-SHA256:DHE-RSA-AES128-SHA256:ECDHE-RSA-AES256-SHA384:",
            "DHE-RSA-AES256-SHA256:HIGH:!aNULL:!eNULL:!EXPORT:!DES:!RC4:!MD5:!PSK:!SRP:!CAMELLIA"
        ));
    Fingerprint {
        alpn: alpn.to_vec(),
        disable_alpn: Some(alpn.is_empty()),
        min_tls: Some(TlsVersion::Tls12),
        max_tls: Some(TlsVersion::Tls13),
        ..Default::default()
    }
    .apply(builder.tls_backend(TlsBackend::OpenSsl), tls)
}

#[cfg(all(
    feature = "wreq",
    not(any(target_os = "linux", target_arch = "wasm32"))
))]
fn node(builder: wreq::ClientBuilder, alpn: &[Alpn]) -> Result<wreq::ClientBuilder, crate::Error> {
    Fingerprint {
        cipher_list: Some(concat!(
            "TLS_AES_256_GCM_SHA384:TLS_CHACHA20_POLY1305_SHA256:TLS_AES_128_GCM_SHA256:",
            "ECDHE-RSA-AES128-GCM-SHA256:ECDHE-ECDSA-AES128-GCM-SHA256:",
            "ECDHE-RSA-AES256-GCM-SHA384:ECDHE-ECDSA-AES256-GCM-SHA384:DHE-RSA-AES128-GCM-SHA256:",
            "ECDHE-RSA-AES128-SHA256:DHE-RSA-AES128-SHA256:ECDHE-RSA-AES256-SHA384:",
            "DHE-RSA-AES256-SHA256:DHE-RSA-AES256-GCM-SHA384:",
            "ECDHE-ECDSA-CHACHA20-POLY1305:ECDHE-RSA-CHACHA20-POLY1305:",
            "ECDHE-ECDSA-AES256-SHA384:ECDHE-ECDSA-AES128-SHA256:",
            "ECDHE-ECDSA-AES256-SHA:ECDHE-RSA-AES256-SHA:DHE-RSA-AES256-SHA:",
            "ECDHE-ECDSA-AES128-SHA:ECDHE-RSA-AES128-SHA:DHE-RSA-AES128-SHA:",
            "AES256-GCM-SHA384:AES128-GCM-SHA256:AES256-SHA256:AES128-SHA256:AES256-SHA:AES128-SHA"
        ).into()),
        ..openssl_profile(alpn)
    }.apply(builder, wreq::tls::TlsOptions::builder())
}

#[cfg(all(
    feature = "wreq",
    not(any(target_os = "linux", target_arch = "wasm32"))
))]
fn openssl_profile(alpn: &[Alpn]) -> Fingerprint {
    let mut extensions = vec![65281, 0, 11, 10, 35, 23, 13, 43, 45, 51];
    if !alpn.is_empty() {
        extensions.insert(5, 16);
    }
    Fingerprint {
        alpn: alpn.to_vec(),
        disable_alpn: Some(alpn.is_empty()),
        curves_list: Some("X25519MLKEM768:X25519:P-256:P-384:P-521:ffdhe2048:ffdhe3072".into()),
        sigalgs_list: Some(
            concat!(
                "mldsa65:mldsa87:mldsa44:ecdsa_secp256r1_sha256:ecdsa_secp384r1_sha384:",
                "ecdsa_secp521r1_sha512:ed25519:rsa_pss_rsae_sha256:rsa_pss_rsae_sha384:",
                "rsa_pss_rsae_sha512:rsa_pkcs1_sha256:rsa_pkcs1_sha384:rsa_pkcs1_sha512"
            )
            .into(),
        ),
        extension_permutation: Some(extensions),
        ..http1()
    }
}

/// Claude Code 2.1.358. Its SDK requests go through Bun's `fetch`, the others through axios.
#[cfg(all(feature = "wreq", not(target_arch = "wasm32")))]
fn claude_fingerprint(sdk: bool) -> Fingerprint {
    let (ciphers, extensions) = if sdk {
        (
            concat!(
                "TLS_AES_128_GCM_SHA256:TLS_AES_256_GCM_SHA384:TLS_CHACHA20_POLY1305_SHA256:",
                "ECDHE-ECDSA-AES128-GCM-SHA256:ECDHE-RSA-AES128-GCM-SHA256:",
                "ECDHE-ECDSA-AES256-GCM-SHA384:ECDHE-RSA-AES256-GCM-SHA384:",
                "ECDHE-ECDSA-CHACHA20-POLY1305:ECDHE-RSA-CHACHA20-POLY1305:",
                "ECDHE-ECDSA-AES128-SHA:ECDHE-RSA-AES128-SHA:",
                "ECDHE-ECDSA-AES256-SHA:ECDHE-RSA-AES256-SHA:",
                "AES128-GCM-SHA256:AES256-GCM-SHA384:AES128-SHA:AES256-SHA"
            ),
            vec![0, 23, 65281, 10, 11, 35, 16, 5, 13, 18, 51, 45, 43],
        )
    } else {
        (
            concat!(
                "TLS_AES_128_GCM_SHA256:TLS_AES_256_GCM_SHA384:TLS_CHACHA20_POLY1305_SHA256:",
                "ECDHE-RSA-AES128-GCM-SHA256:ECDHE-ECDSA-AES128-GCM-SHA256:",
                "ECDHE-RSA-AES256-GCM-SHA384:ECDHE-ECDSA-AES256-GCM-SHA384:",
                "ECDHE-RSA-AES128-SHA256:",
                "ECDHE-ECDSA-CHACHA20-POLY1305:ECDHE-RSA-CHACHA20-POLY1305:",
                "ECDHE-ECDSA-AES128-SHA:ECDHE-RSA-AES128-SHA:",
                "ECDHE-ECDSA-AES256-SHA:ECDHE-RSA-AES256-SHA:",
                "AES128-GCM-SHA256:AES256-GCM-SHA384:AES128-SHA:AES256-SHA"
            ),
            vec![0, 23, 65281, 10, 11, 35, 16, 13, 51, 45, 43],
        )
    };
    Fingerprint {
        cipher_list: Some(ciphers.into()),
        curves_list: Some("X25519MLKEM768:X25519:P-256:P-384".into()),
        sigalgs_list: Some(
            concat!(
                "mldsa65:mldsa87:mldsa44:ecdsa_secp256r1_sha256:rsa_pss_rsae_sha256:",
                "rsa_pkcs1_sha256:ecdsa_secp384r1_sha384:rsa_pss_rsae_sha384:rsa_pkcs1_sha384:",
                "rsa_pss_rsae_sha512:rsa_pkcs1_sha512:ed25519:ecdsa_secp521r1_sha512:rsa_pkcs1_sha1"
            )
            .into(),
        ),
        extension_permutation: Some(extensions),
        ocsp_stapling: Some(sdk),
        signed_cert_timestamps: Some(sdk),
        ..http1()
    }
}

/// Picks the handshake Claude Code uses for each path.
#[cfg(all(feature = "wreq", not(target_arch = "wasm32")))]
pub(crate) struct ClaudeClient {
    pub(crate) sdk: crate::Client,
    pub(crate) other: crate::Client,
}

#[cfg(all(feature = "wreq", not(target_arch = "wasm32")))]
impl ClaudeClient {
    fn select(&self, path: &str) -> &crate::Client {
        // A custom base URL can put a prefix before these.
        let sdk = [
            "/v1/messages",
            "/v1/models",
            "/api/eval/",
            "/api/event_logging/",
        ]
        .iter()
        .any(|route| path.contains(route));
        if sdk { &self.sdk } else { &self.other }
    }
}

#[cfg(all(feature = "wreq", not(target_arch = "wasm32")))]
impl crate::OutboundClient for ClaudeClient {
    fn send<'a>(
        &'a self,
        request: http::Request<HttpBody>,
    ) -> CapabilityFuture<'a, Result<WireResponse<HttpBody>, CapabilityError>> {
        self.select(request.uri().path()).send(request)
    }

    fn connect<'a>(
        &'a self,
        request: http::Request<()>,
    ) -> CapabilityFuture<'a, Result<UpstreamConnection, CapabilityError>> {
        self.other.connect(request)
    }
}

/// Copilot CLI compresses generation requests. When one is refused, it sends the plain body
/// and stops compressing once that works.
#[cfg(all(feature = "wreq", not(target_arch = "wasm32")))]
pub(crate) struct CopilotClient {
    inner: crate::Client,
    plain: std::sync::atomic::AtomicBool,
}

#[cfg(all(feature = "wreq", not(target_arch = "wasm32")))]
impl CopilotClient {
    pub(crate) fn new(inner: crate::Client) -> Self {
        Self {
            inner,
            plain: false.into(),
        }
    }

    /// The body as the CLI's streaming encoder writes it, or None to send it unchanged.
    fn compress(
        &self,
        method: &http::Method,
        path: &str,
        headers: &http::HeaderMap,
        body: &[u8],
    ) -> Option<Vec<u8>> {
        let generation = ["/chat/completions", "/responses", "/v1/messages"]
            .iter()
            .any(|route| path.ends_with(route));
        if method != http::Method::POST
            || !generation
            || headers.contains_key(http::header::CONTENT_ENCODING)
            || self.plain.load(std::sync::atomic::Ordering::Relaxed)
        {
            return None;
        }
        // `encode_all` would record the length in the frame, which the CLI does not.
        let mut encoder = zstd::stream::write::Encoder::new(Vec::new(), 1).ok()?;
        std::io::Write::write_all(&mut encoder, body).ok()?;
        encoder.finish().ok()
    }

    fn refused(status: http::StatusCode) -> bool {
        matches!(
            status,
            http::StatusCode::BAD_REQUEST | http::StatusCode::UNSUPPORTED_MEDIA_TYPE
        )
    }

    fn retried(&self, status: http::StatusCode) {
        if status.is_success() {
            self.plain.store(true, std::sync::atomic::Ordering::Relaxed);
        }
    }
}

#[cfg(all(feature = "wreq", not(target_arch = "wasm32")))]
impl crate::OutboundClient for CopilotClient {
    fn send<'a>(
        &'a self,
        request: http::Request<HttpBody>,
    ) -> CapabilityFuture<'a, Result<WireResponse<HttpBody>, CapabilityError>> {
        Box::pin(async move {
            let (parts, body) = request.into_parts();
            let HttpBody::Bytes(body) = body else {
                return self
                    .inner
                    .send(http::Request::from_parts(parts, body))
                    .await;
            };
            let compressed = self.compress(&parts.method, parts.uri.path(), &parts.headers, &body);
            let compressing = compressed.is_some();
            if let Some(compressed) = compressed {
                let mut parts = parts.clone();
                parts.headers.insert(
                    http::header::CONTENT_ENCODING,
                    http::HeaderValue::from_static("zstd"),
                );
                let body = HttpBody::Bytes(compressed.into());
                let response = self
                    .inner
                    .send(http::Request::from_parts(parts, body))
                    .await?;
                if !Self::refused(response.status) {
                    return Ok(response);
                }
            }
            let response = self
                .inner
                .send(http::Request::from_parts(parts, HttpBody::Bytes(body)))
                .await?;
            if compressing {
                self.retried(response.status);
            }
            Ok(response)
        })
    }

    fn connect<'a>(
        &'a self,
        request: http::Request<()>,
    ) -> CapabilityFuture<'a, Result<UpstreamConnection, CapabilityError>> {
        self.inner.connect(request)
    }
}
