//! HTTPS on the shared listener, and the plain listener that proves control of
//! the names in the certificate.
use arc_swap::ArcSwapOption;
use axum::{
    Router,
    extract::{Path, Request, State},
    http::{HeaderMap, Method, StatusCode, Uri, header},
    response::{IntoResponse, Redirect, Response},
    routing::get,
};
use std::{
    collections::HashMap,
    io,
    net::SocketAddr,
    sync::{Arc, PoisonError, RwLock},
    time::Duration,
};
use tokio::{
    net::{TcpListener, TcpStream},
    task::JoinSet,
    time,
};
use tokio_rustls::{
    TlsAcceptor,
    rustls::{
        ServerConfig,
        crypto::{CryptoProvider, ring},
        pki_types::{CertificateDer, PrivateKeyDer, pem::PemObject},
        server::{ClientHello, ResolvesServerCert},
        sign::CertifiedKey,
    },
    server::TlsStream,
};

const HANDSHAKE: Duration = Duration::from_secs(10);
const HANDSHAKES: usize = 1024;
/// Offered only by a server that validates a TLS-ALPN-01 challenge.
const ACME: &[u8] = b"acme-tls/1";

/// The certificate in use. Replacing it affects new connections only. Without
/// one every handshake fails.
#[derive(Clone, Debug, Default)]
pub struct Certificate(Arc<Certificates>);

#[derive(Debug, Default)]
struct Certificates {
    current: ArcSwapOption<CertifiedKey>,
    /// Answers of the TLS-ALPN-01 challenge by server name.
    proofs: RwLock<HashMap<String, Arc<CertifiedKey>>>,
}

type Parsed = (Vec<CertificateDer<'static>>, PrivateKeyDer<'static>);

fn parse(chain: &str, key: &str) -> io::Result<Parsed> {
    let chain = CertificateDer::pem_slice_iter(chain.as_bytes())
        .collect::<Result<Vec<_>, _>>()
        .map_err(io::Error::other)?;
    let key = PrivateKeyDer::from_pem_slice(key.as_bytes()).map_err(io::Error::other)?;
    Ok((chain, key))
}

impl Certificate {
    pub fn replace(&self, chain: &str, key: &str) -> io::Result<()> {
        let (chain, key) = parse(chain, key)?;
        let current = CertifiedKey::from_der(chain, key, &provider()).map_err(io::Error::other)?;
        self.0.current.store(Some(Arc::new(current)));
        Ok(())
    }

    /// Show this certificate to a server that validates `name`.
    pub fn prove(&self, name: String, chain: &str, key: &str) -> io::Result<()> {
        let (chain, key) = parse(chain, key)?;
        let key = provider().key_provider.load_private_key(key);
        // `from_der` refuses the critical extension that holds the proof.
        let proof = Arc::new(CertifiedKey::new(chain, key.map_err(io::Error::other)?));
        let mut proofs = self
            .0
            .proofs
            .write()
            .unwrap_or_else(PoisonError::into_inner);
        proofs.insert(name, proof);
        Ok(())
    }

    pub fn clear_proofs(&self) {
        let mut proofs = self
            .0
            .proofs
            .write()
            .unwrap_or_else(PoisonError::into_inner);
        proofs.clear();
    }

    fn acceptor(self) -> io::Result<TlsAcceptor> {
        let mut config = ServerConfig::builder_with_provider(Arc::new(provider()))
            .with_safe_default_protocol_versions()
            .map_err(io::Error::other)?
            .with_no_client_auth()
            .with_cert_resolver(Arc::new(self));
        config.alpn_protocols = vec![b"h2".to_vec(), b"http/1.1".to_vec(), ACME.to_vec()];
        Ok(TlsAcceptor::from(Arc::new(config)))
    }
}

// The other backend would be the second one in the binary.
#[expect(deprecated)]
fn provider() -> CryptoProvider {
    ring::default_provider()
}

impl ResolvesServerCert for Certificate {
    fn resolve(&self, hello: ClientHello<'_>) -> Option<Arc<CertifiedKey>> {
        let validates = hello
            .alpn()
            .is_some_and(|mut offered| offered.any(|protocol| protocol == ACME));
        if !validates {
            return self.0.current.load_full();
        }
        let name = hello.server_name()?.to_ascii_lowercase();
        let proofs = self.0.proofs.read().unwrap_or_else(PoisonError::into_inner);
        proofs.get(&name).cloned()
    }
}

/// Handshakes run beside each other, so a slow client delays nobody.
pub struct TlsListener {
    listener: TcpListener,
    acceptor: TlsAcceptor,
    handshakes: JoinSet<Option<(TlsStream<TcpStream>, SocketAddr)>>,
}

impl TlsListener {
    pub(crate) fn new(listener: TcpListener, certificate: Certificate) -> io::Result<Self> {
        Ok(Self {
            listener,
            acceptor: certificate.acceptor()?,
            handshakes: JoinSet::new(),
        })
    }
}

async fn handshake(
    acceptor: TlsAcceptor,
    stream: TcpStream,
    peer: SocketAddr,
) -> Option<(TlsStream<TcpStream>, SocketAddr)> {
    match time::timeout(HANDSHAKE, acceptor.accept(stream)).await {
        // The handshake was all that the validation needs.
        Ok(Ok(stream)) if stream.get_ref().1.alpn_protocol() == Some(ACME) => None,
        Ok(Ok(stream)) => Some((stream, peer)),
        Ok(Err(error)) => {
            tracing::debug!(%peer, %error, "TLS handshake failed");
            None
        }
        Err(_) => None,
    }
}

impl axum::serve::Listener for TlsListener {
    type Io = TlsStream<TcpStream>;
    type Addr = SocketAddr;

    async fn accept(&mut self) -> (Self::Io, Self::Addr) {
        loop {
            tokio::select! {
                Some(done) = self.handshakes.join_next() => {
                    if let Ok(Some(accepted)) = done {
                        return accepted;
                    }
                }
                (stream, peer) = axum::serve::Listener::accept(&mut self.listener),
                    if self.handshakes.len() < HANDSHAKES =>
                {
                    self.handshakes.spawn(handshake(self.acceptor.clone(), stream, peer));
                }
            }
        }
    }

    fn local_addr(&self) -> io::Result<Self::Addr> {
        self.listener.local_addr()
    }
}

/// Answers of the HTTP-01 challenge by token.
#[derive(Clone, Default)]
pub struct Challenges(Arc<RwLock<HashMap<String, String>>>);

impl Challenges {
    pub fn insert(&self, token: String, answer: String) {
        let mut answers = self.0.write().unwrap_or_else(PoisonError::into_inner);
        answers.insert(token, answer);
    }

    pub fn clear(&self) {
        let mut answers = self.0.write().unwrap_or_else(PoisonError::into_inner);
        answers.clear();
    }

    fn get(&self, token: &str) -> Option<String> {
        let answers = self.0.read().unwrap_or_else(PoisonError::into_inner);
        answers.get(token).cloned()
    }

    /// Everything else is sent to HTTPS on `port`.
    pub async fn serve(self, listener: TcpListener, port: u16) -> io::Result<()> {
        let router = Router::new()
            .route("/.well-known/acme-challenge/{token}", get(answer))
            .with_state(self)
            .fallback(move |request: Request| async move { redirect(&request, port) });
        axum::serve(listener, router).await
    }
}

async fn answer(State(challenges): State<Challenges>, Path(token): Path<String>) -> Response {
    match challenges.get(&token) {
        Some(answer) => answer.into_response(),
        None => StatusCode::NOT_FOUND.into_response(),
    }
}

/// Requests with a body carry a key as well. Refusing them shows the mistake,
/// where a redirect would hide it.
fn redirect(request: &Request, port: u16) -> Response {
    if !matches!(*request.method(), Method::GET | Method::HEAD) {
        return (StatusCode::FORBIDDEN, "use https").into_response();
    }
    match target(request.uri(), request.headers(), port) {
        Some(target) => Redirect::permanent(&target).into_response(),
        None => StatusCode::BAD_REQUEST.into_response(),
    }
}

fn target(uri: &Uri, headers: &HeaderMap, port: u16) -> Option<String> {
    let host = headers.get(header::HOST)?.to_str().ok()?;
    let host: axum::http::uri::Authority = host.parse().ok()?;
    let host = host.host();
    let path = uri.path_and_query().map_or("/", |path| path.as_str());
    Some(match port {
        443 => format!("https://{host}{path}"),
        _ => format!("https://{host}:{port}{path}"),
    })
}
