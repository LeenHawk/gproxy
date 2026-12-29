//! Native CLI transports shared by the channels and the connection profile
//! catalogue. Request headers and representation decoders belong to channels.
//! Measurements are of first handshakes, without session resumption.
use crate::{Alpn, Backend, ConnectionConfig, EmulationConfig, Fingerprint, TlsVersion};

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

/// Claude Code 2.1.358, Linux and Windows x64, api.anthropic.com.
pub fn claude() -> ConnectionConfig {
    wreq(Fingerprint {
        cipher_list: Some(concat!(
            "TLS_AES_128_GCM_SHA256:TLS_AES_256_GCM_SHA384:TLS_CHACHA20_POLY1305_SHA256:",
            "ECDHE-RSA-AES128-GCM-SHA256:ECDHE-ECDSA-AES128-GCM-SHA256:",
            "ECDHE-RSA-AES256-GCM-SHA384:ECDHE-ECDSA-AES256-GCM-SHA384:ECDHE-RSA-AES128-SHA256:",
            "ECDHE-ECDSA-CHACHA20-POLY1305:ECDHE-RSA-CHACHA20-POLY1305:",
            "ECDHE-ECDSA-AES128-SHA:ECDHE-RSA-AES128-SHA:ECDHE-ECDSA-AES256-SHA:ECDHE-RSA-AES256-SHA:",
            "AES128-GCM-SHA256:AES256-GCM-SHA384:AES128-SHA:AES256-SHA"
        ).into()),
        curves_list: Some("X25519MLKEM768:X25519:P-256:P-384".into()),
        sigalgs_list: Some(concat!(
            "mldsa65:mldsa87:mldsa44:ecdsa_secp256r1_sha256:rsa_pss_rsae_sha256:",
            "rsa_pkcs1_sha256:ecdsa_secp384r1_sha384:rsa_pss_rsae_sha384:rsa_pkcs1_sha384:",
            "rsa_pss_rsae_sha512:rsa_pkcs1_sha512:ed25519:ecdsa_secp521r1_sha512:rsa_pkcs1_sha1"
        ).into()),
        extension_permutation: Some(vec![0,23,65281,10,11,35,16,13,51,45,43]),
        ..http1()
    })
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

/// Codex uses platform TLS for HTTP and rustls for WebSocket upgrades.
pub fn codex() -> ConnectionConfig {
    ConnectionConfig {
        backend: Backend::ReqwestNative,
        redirect_max_hops: 10,
        ..rustls_client(RustlsProfile::Codex)
    }
}

/// Kiro CLI 3.7.0, Linux x64.
pub fn kiro() -> ConnectionConfig {
    rustls_client(RustlsProfile::Kiro)
}

/// Copilot CLI 1.0.77, Linux x64.
pub fn copilot() -> ConnectionConfig {
    rustls_client(RustlsProfile::Copilot)
}

fn rustls_client(profile: RustlsProfile) -> ConnectionConfig {
    ConnectionConfig {
        backend: Backend::Reqwest,
        emulation: Some(EmulationConfig::Rustls { profile }),
        ..Default::default()
    }
}

/// The profile applies to the rustls leg of the selected transport.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RustlsProfile {
    Codex,
    Kiro,
    Copilot,
}

#[cfg(all(feature = "reqwest", not(target_arch = "wasm32")))]
impl RustlsProfile {
    pub(crate) fn tls(self) -> Result<rustls::ClientConfig, rustls::Error> {
        use rustls::crypto::aws_lc_rs::{default_provider, kx_group::*};
        use rustls_platform_verifier::BuilderVerifierExt;

        let mut provider = default_provider();
        provider.kx_groups = match self {
            Self::Codex | Self::Kiro => vec![X25519MLKEM768, X25519, SECP256R1, SECP384R1],
            Self::Copilot => vec![X25519, SECP256R1, SECP384R1, X25519MLKEM768],
        };
        let mut tls = rustls::ClientConfig::builder_with_provider(provider.into())
            .with_safe_default_protocol_versions()?
            .with_platform_verifier()?
            .with_no_client_auth();
        // http1_only alone still advertises HTTP/1.1. Kiro and Codex WS omit ALPN.
        if self == Self::Copilot {
            tls.alpn_protocols = vec![b"http/1.1".to_vec()];
        }
        Ok(tls)
    }
}

/// Gemini CLI 0.58.0 on Node 22, OAuth transport. BoringSSL implements a
/// subset of the OpenSSL cipher suites, groups and signature algorithms.
pub fn gemini() -> ConnectionConfig {
    wreq(Fingerprint {
        alpn: vec![],
        disable_alpn: Some(true),
        cipher_list: Some(concat!(
            "TLS_AES_256_GCM_SHA384:TLS_CHACHA20_POLY1305_SHA256:TLS_AES_128_GCM_SHA256:",
            "ECDHE-RSA-AES128-GCM-SHA256:ECDHE-ECDSA-AES128-GCM-SHA256:",
            "ECDHE-RSA-AES256-GCM-SHA384:ECDHE-ECDSA-AES256-GCM-SHA384:ECDHE-RSA-AES128-SHA256:",
            "ECDHE-ECDSA-CHACHA20-POLY1305:ECDHE-RSA-CHACHA20-POLY1305:",
            "ECDHE-ECDSA-AES128-SHA:ECDHE-RSA-AES128-SHA:ECDHE-ECDSA-AES256-SHA:ECDHE-RSA-AES256-SHA:",
            "AES256-GCM-SHA384:AES128-GCM-SHA256:AES256-SHA:AES128-SHA"
        ).into()),
        curves_list: Some("X25519MLKEM768:X25519:P-256:P-384:P-521".into()),
        sigalgs_list: Some(concat!(
            "mldsa65:mldsa87:mldsa44:ecdsa_secp256r1_sha256:ecdsa_secp384r1_sha384:",
            "ecdsa_secp521r1_sha512:ed25519:rsa_pss_rsae_sha256:rsa_pss_rsae_sha384:",
            "rsa_pss_rsae_sha512:rsa_pkcs1_sha256:rsa_pkcs1_sha384:rsa_pkcs1_sha512"
        ).into()),
        extension_permutation: Some(vec![65281,0,11,10,35,23,13,43,45,51]),
        ..http1()
    })
}
