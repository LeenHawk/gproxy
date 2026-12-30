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
    sync::{
        Arc, PoisonError, RwLock,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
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
use tokio_util::either::Either;

const HANDSHAKE: Duration = Duration::from_secs(10);
const HANDSHAKES: usize = 1024;
/// Offered only by a server that validates a TLS-ALPN-01 challenge.
const ACME: &[u8] = b"acme-tls/1";
/// The first byte of every TLS connection. No HTTP request begins with it.
const HANDSHAKE_RECORD: u8 = 22;
const REFUSAL: &[u8] = b"HTTP/1.1 400 Bad Request\r\ncontent-type: text/plain\r\n\
    content-length: 31\r\nconnection: close\r\n\r\nThis port speaks HTTPS. Use it\n";

/// The certificate in use and whether the listener speaks TLS at all. Changes
/// affect new connections only.
#[derive(Clone, Debug, Default)]
pub struct Certificate(Arc<Certificates>);

#[derive(Debug, Default)]
struct Certificates {
    enabled: AtomicBool,
    /// Refuse plain HTTP even without a certificate.
    strict: AtomicBool,
    current: ArcSwapOption<CertifiedKey>,
    /// Answers of the TLS-ALPN-01 challenge by server name.
    proofs: RwLock<HashMap<String, Arc<CertifiedKey>>>,
}

type Parsed = (Vec<CertificateDer<'static>>, PrivateKeyDer<'static>);

fn invalid(what: &str, error: impl std::fmt::Display) -> io::Error {
    io::Error::other(format!("{what} is not valid PEM: {error}"))
}

fn parse(chain: &str, key: &str) -> io::Result<Parsed> {
    let chain = CertificateDer::pem_slice_iter(chain.as_bytes())
        .collect::<Result<Vec<_>, _>>()
        .map_err(|e| invalid("the certificate", e))?;
    let key =
        PrivateKeyDer::from_pem_slice(key.as_bytes()).map_err(|e| invalid("the private key", e))?;
    if chain.is_empty() {
        return Err(io::Error::other("there is no certificate in the PEM text"));
    }
    Ok((chain, key))
}

/// Whether the listener could serve this.
pub(crate) fn check(chain: &str, key: &str) -> io::Result<()> {
    Certificate::default().replace(chain, key)
}

impl Certificate {
    pub fn enable(&self, strict: bool) {
        self.0.strict.store(strict, Ordering::Relaxed);
        self.0.enabled.store(true, Ordering::Relaxed);
    }

    /// Back to plain HTTP.
    pub fn disable(&self) {
        self.0.enabled.store(false, Ordering::Relaxed);
        self.0.current.store(None);
    }

    /// The server certificate itself in DER.
    pub fn leaf(&self) -> Option<Vec<u8>> {
        let current = self.0.current.load_full()?;
        Some(current.cert.first()?.to_vec())
    }

    fn enabled(&self) -> bool {
        self.0.enabled.load(Ordering::Relaxed)
    }

    fn accepts_plain(&self) -> bool {
        !self.0.strict.load(Ordering::Relaxed) && self.0.current.load().is_none()
    }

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

type Accepted = (Either<TcpStream, TlsStream<TcpStream>>, SocketAddr);

/// Handshakes run beside each other, so a slow client delays nobody.
pub struct TlsListener {
    listener: TcpListener,
    certificate: Certificate,
    acceptor: TlsAcceptor,
    handshakes: JoinSet<Option<Accepted>>,
}

impl TlsListener {
    pub(crate) fn new(listener: TcpListener, certificate: Certificate) -> io::Result<Self> {
        Ok(Self {
            listener,
            acceptor: certificate.clone().acceptor()?,
            certificate,
            handshakes: JoinSet::new(),
        })
    }
}

async fn handshake(
    acceptor: TlsAcceptor,
    certificate: Certificate,
    mut stream: TcpStream,
) -> io::Result<Option<Either<TcpStream, TlsStream<TcpStream>>>> {
    let mut first = [0];
    if stream.peek(&mut first).await? == 0 {
        return Ok(None);
    }
    if first[0] != HANDSHAKE_RECORD {
        if certificate.accepts_plain() {
            return Ok(Some(Either::Left(stream)));
        }
        stream.write_all(REFUSAL).await?;
        stream.shutdown().await?;
        // Closing with unread data would reset the connection before the
        // client reads the answer.
        let mut rest = [0; 1024];
        while stream.read(&mut rest).await? > 0 {}
        return Ok(None);
    }
    let stream = acceptor.accept(stream).await?;
    // The handshake was all that the validation needs.
    let validated = stream.get_ref().1.alpn_protocol() == Some(ACME);
    Ok((!validated).then_some(Either::Right(stream)))
}

impl axum::serve::Listener for TlsListener {
    type Io = Either<TcpStream, TlsStream<TcpStream>>;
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
                    if !self.certificate.enabled() {
                        return (Either::Left(stream), peer);
                    }
                    let work = handshake(self.acceptor.clone(), self.certificate.clone(), stream);
                    self.handshakes.spawn(async move {
                        match time::timeout(HANDSHAKE, work).await {
                            Ok(Ok(stream)) => stream.map(|stream| (stream, peer)),
                            Ok(Err(error)) => {
                                tracing::debug!(%peer, %error, "TLS handshake failed");
                                None
                            }
                            Err(_) => None,
                        }
                    });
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
