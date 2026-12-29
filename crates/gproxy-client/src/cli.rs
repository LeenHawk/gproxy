//! CLI identities whose HTTP and WebSocket handshakes differ, or that need more
//! than a [`Fingerprint`] can say. Channels name them; the other captured
//! clients arrive as complete fingerprints.
#[cfg(all(feature = "wreq", not(target_arch = "wasm32")))]
use crate::{Alpn, Fingerprint, TlsVersion};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CliProfile {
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
        use wreq::tls::{KeyShare, TlsOptions};
        match self {
            Self::Gemini => return node(builder, &[]),
            Self::CommandCode => return node(builder, &[Alpn::Http1, Alpn::Http2]),
            Self::KimiCode => return node(builder, &[Alpn::Http1]),
            _ => {}
        }
        let mut tls = TlsOptions::builder();
        if self == Self::Codex && !websocket {
            let mut fp = openssl_profile();
            fp.cipher_list = Some(concat!(
                "TLS_AES_256_GCM_SHA384:TLS_CHACHA20_POLY1305_SHA256:TLS_AES_128_GCM_SHA256:",
                "ECDHE-ECDSA-AES256-GCM-SHA384:ECDHE-RSA-AES256-GCM-SHA384:DHE-RSA-AES256-GCM-SHA384:",
                "ECDHE-ECDSA-CHACHA20-POLY1305:ECDHE-RSA-CHACHA20-POLY1305:",
                "ECDHE-ECDSA-AES128-GCM-SHA256:ECDHE-RSA-AES128-GCM-SHA256:DHE-RSA-AES128-GCM-SHA256:",
                "ECDHE-ECDSA-AES256-SHA384:ECDHE-RSA-AES256-SHA384:DHE-RSA-AES256-SHA256:",
                "ECDHE-ECDSA-AES128-SHA256:ECDHE-RSA-AES128-SHA256:DHE-RSA-AES128-SHA256:",
                "ECDHE-ECDSA-AES256-SHA:ECDHE-RSA-AES256-SHA:DHE-RSA-AES256-SHA:",
                "ECDHE-ECDSA-AES128-SHA:ECDHE-RSA-AES128-SHA:DHE-RSA-AES128-SHA:",
                "AES256-GCM-SHA384:AES128-GCM-SHA256:AES256-SHA256:AES128-SHA256:AES256-SHA:AES128-SHA"
            ).into());
            return fp.apply(builder, tls);
        }

        // The rustls clients randomize extension order. BoringSSL cannot
        // reproduce their SCSV, so keep its secure renegotiation indication.
        tls = tls.permute_extensions(true);
        let copilot = self == Self::Copilot;
        if copilot {
            tls = tls.key_shares(vec![KeyShare::X25519]);
        }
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
                Self::Copilot => vec![Alpn::Http1],
                _ => vec![],
            },
            disable_alpn: Some(matches!(self, Self::Codex | Self::Kiro)),
            ocsp_stapling: Some(true),
            curves_list: Some(
                if copilot {
                    "X25519:P-256:P-384:X25519MLKEM768"
                } else {
                    "X25519MLKEM768:X25519:P-256:P-384"
                }
                .into(),
            ),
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

#[cfg(all(feature = "wreq", not(target_arch = "wasm32")))]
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
    let mut fp = openssl_profile();
    if !alpn.is_empty() {
        fp.disable_alpn = None;
        fp.alpn = alpn.to_vec();
        fp.extension_permutation = Some(vec![65281, 0, 11, 10, 35, 16, 23, 13, 43, 45, 51]);
    }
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
        ..fp
    }.apply(builder, wreq::tls::TlsOptions::builder())
}

#[cfg(all(feature = "wreq", not(target_arch = "wasm32")))]
fn openssl_profile() -> Fingerprint {
    Fingerprint {
        alpn: vec![],
        disable_alpn: Some(true),
        curves_list: Some("X25519MLKEM768:X25519:P-256:P-384:P-521:ffdhe2048:ffdhe3072".into()),
        sigalgs_list: Some(
            concat!(
                "mldsa65:mldsa87:mldsa44:ecdsa_secp256r1_sha256:ecdsa_secp384r1_sha384:",
                "ecdsa_secp521r1_sha512:ed25519:rsa_pss_rsae_sha256:rsa_pss_rsae_sha384:",
                "rsa_pss_rsae_sha512:rsa_pkcs1_sha256:rsa_pkcs1_sha384:rsa_pkcs1_sha512"
            )
            .into(),
        ),
        extension_permutation: Some(vec![65281, 0, 11, 10, 35, 23, 13, 43, 45, 51]),
        ..http1()
    }
}
