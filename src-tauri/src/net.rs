//! Ce que le serveur et l'appli partagent : la forme des échanges, le chiffrement et l'invitation.
use base64::{Engine, prelude::BASE64_URL_SAFE_NO_PAD};
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::{io, sync::Arc, time::Duration};
use tokio::{
    io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt},
    net::TcpStream,
};
use tokio_rustls::{
    TlsAcceptor, TlsConnector,
    client::TlsStream,
    rustls::{
        self, CertificateError, ClientConfig, DigitallySignedStruct, ServerConfig, SignatureScheme,
        client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier},
        crypto::{CryptoProvider, ring, verify_tls12_signature, verify_tls13_signature},
        pki_types::{CertificateDer, PrivateKeyDer, PrivatePkcs8KeyDer, ServerName, UnixTime},
        version::TLS13,
    },
};

/// Taille maximale d'une demande : avant l'identification, puis une fois connecté (images de profil).
pub const MAX_STRANGER: usize = 8 * 1024;
pub const MAX_REQUEST: usize = 1024 * 1024;
/// Taille maximale d'une réponse reçue par l'appli.
pub const MAX_REPLY: usize = 4 * 1024 * 1024;

const MAX_PACKET: usize = 2048;

pub type Fingerprint = [u8; 32];
pub type Key = [u8; 16];

pub fn sha256(data: &[u8]) -> Fingerprint {
    Sha256::digest(data).into()
}

/// Un échange = sa taille sur 4 octets, puis du JSON.
pub async fn read_frame(from: &mut (impl AsyncRead + Unpin), max: usize) -> io::Result<Value> {
    let size = from.read_u32().await? as usize;
    if size > max {
        return Err(io::Error::new(io::ErrorKind::InvalidData, "message trop gros"));
    }
    let mut data = vec![0; size];
    from.read_exact(&mut data).await?;
    serde_json::from_slice(&data).map_err(io::Error::from)
}

pub async fn write_frame(to: &mut (impl AsyncWrite + Unpin), value: &Value) -> io::Result<()> {
    let data = value.to_string().into_bytes();
    let mut frame = Vec::with_capacity(data.len() + 4);
    frame.extend((data.len() as u32).to_be_bytes());
    frame.extend(data);
    to.write_all(&frame).await?;
    to.flush().await
}

/// Un paquet de son = sa taille sur 2 octets, puis son contenu.
pub async fn read_packet(from: &mut (impl AsyncRead + Unpin)) -> io::Result<Vec<u8>> {
    let size = from.read_u16().await? as usize;
    if size > MAX_PACKET {
        return Err(io::Error::new(io::ErrorKind::InvalidData, "paquet trop gros"));
    }
    let mut data = vec![0; size];
    from.read_exact(&mut data).await?;
    Ok(data)
}
pub async fn write_packet(to: &mut (impl AsyncWrite + Unpin), data: &[u8]) -> io::Result<()> {
    let mut packet = Vec::with_capacity(data.len() + 2);
    packet.extend((data.len() as u16).to_be_bytes());
    packet.extend(data);
    to.write_all(&packet).await?;
    to.flush().await
}

/// L'invitation contient l'adresse du serveur, l'empreinte de son certificat et une clé.
/// L'empreinte assure à l'appli qu'elle parle au bon PC. La clé est demandée en premier par le
/// serveur : sans invitation, on ne peut même pas essayer un mot de passe.
#[derive(Clone, Debug, PartialEq)]
pub struct Invite {
    pub address: String,
    pub fingerprint: Fingerprint,
    pub key: Key,
}

impl Invite {
    pub fn encode(&self) -> String {
        let mut data = self.fingerprint.to_vec();
        data.extend(self.key);
        data.extend(self.address.as_bytes());
        format!("palabre-{}", BASE64_URL_SAFE_NO_PAD.encode(data))
    }

    pub fn decode(text: &str) -> Option<Self> {
        let data = BASE64_URL_SAFE_NO_PAD.decode(text.trim().strip_prefix("palabre-")?).ok()?;
        let (fingerprint, rest) = data.split_at_checked(32)?;
        let (key, address) = rest.split_at_checked(16)?;
        let address = String::from_utf8(address.to_vec()).ok()?;
        let (host, port) = address.rsplit_once(':')?;
        if host.is_empty() || port.parse::<u16>().is_err() {
            return None;
        }
        Some(Self { address, fingerprint: fingerprint.try_into().ok()?, key: key.try_into().ok()? })
    }
}

/// « ring » est déjà dans l'appli pour les mises à jour ; l'autre choix demande des outils en plus.
#[allow(deprecated)]
fn provider() -> Arc<CryptoProvider> {
    Arc::new(ring::default_provider())
}

pub fn acceptor(cert: Vec<u8>, key: Vec<u8>) -> Result<TlsAcceptor, rustls::Error> {
    let config = ServerConfig::builder_with_provider(provider())
        .with_protocol_versions(&[&TLS13])?
        .with_no_client_auth()
        .with_single_cert(
            vec![CertificateDer::from(cert)],
            PrivateKeyDer::Pkcs8(PrivatePkcs8KeyDer::from(key)),
        )?;
    Ok(TlsAcceptor::from(Arc::new(config)))
}

/// N'accepte que le certificat dont l'empreinte est dans l'invitation.
#[derive(Debug)]
struct Pinned(Fingerprint, Arc<CryptoProvider>);

impl ServerCertVerifier for Pinned {
    fn verify_server_cert(
        &self,
        cert: &CertificateDer<'_>,
        _: &[CertificateDer<'_>],
        _: &ServerName<'_>,
        _: &[u8],
        _: UnixTime,
    ) -> Result<ServerCertVerified, rustls::Error> {
        if sha256(cert) == self.0 {
            Ok(ServerCertVerified::assertion())
        } else {
            Err(CertificateError::ApplicationVerificationFailure.into())
        }
    }
    fn verify_tls12_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        verify_tls12_signature(message, cert, dss, &self.1.signature_verification_algorithms)
    }
    fn verify_tls13_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        verify_tls13_signature(message, cert, dss, &self.1.signature_verification_algorithms)
    }
    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        self.1.signature_verification_algorithms.supported_schemes()
    }
}

#[derive(Debug, PartialEq)]
pub enum ConnectError {
    /// Le serveur ne répond pas.
    Off,
    /// Quelqu'un répond, mais ce n'est pas le serveur de l'invitation.
    Wrong,
}

pub async fn connect(invite: &Invite) -> Result<TlsStream<TcpStream>, ConnectError> {
    let provider = provider();
    let config = ClientConfig::builder_with_provider(provider.clone())
        .with_protocol_versions(&[&TLS13])
        .map_err(|_| ConnectError::Off)?
        .dangerous()
        .with_custom_certificate_verifier(Arc::new(Pinned(invite.fingerprint, provider)))
        .with_no_client_auth();
    let attempt = async {
        let tcp = TcpStream::connect(&invite.address).await.map_err(|_| ConnectError::Off)?;
        let _ = tcp.set_nodelay(true);
        let name = ServerName::try_from("palabre").expect("nom valide");
        let mut tls = TlsConnector::from(Arc::new(config)).connect(name, tcp).await.map_err(|error| {
            let wrong = error
                .get_ref()
                .and_then(|inner| inner.downcast_ref::<rustls::Error>())
                .is_some_and(|inner| matches!(inner, rustls::Error::InvalidCertificate(_)));
            if wrong { ConnectError::Wrong } else { ConnectError::Off }
        })?;
        tls.write_all(&invite.key).await.map_err(|_| ConnectError::Off)?;
        Ok(tls)
    };
    tokio::time::timeout(Duration::from_secs(8), attempt).await.unwrap_or(Err(ConnectError::Off))
}
