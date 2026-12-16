//! quinn transport profile for games, UDP socket, and TLS for both ends.

use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use quinn::crypto::rustls::{QuicClientConfig, QuicServerConfig};
use rustls::client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier};
use rustls::crypto::{CryptoProvider, verify_tls12_signature, verify_tls13_signature};
use rustls::pki_types::pem::PemObject;
use rustls::pki_types::{CertificateDer, PrivateKeyDer, PrivatePkcs8KeyDer, ServerName, UnixTime};
use rustls::{DigitallySignedStruct, SignatureScheme};
use rustls_platform_verifier::BuilderVerifierExt;
use socket2::{Domain, Protocol, Socket, Type};

use crate::Error;

pub const ALPN: &[u8] = b"godot-quic/1";

/// Tunables shared by both ends.
#[derive(Clone, Debug)]
pub struct Settings {
    /// A silent connection closes after this long.
    pub idle_timeout: Duration,
    /// PING interval that keeps an idle connection open; must stay below `idle_timeout`.
    pub keep_alive: Duration,
    /// Reliable bytes queued per peer before `send` reports `Overflow` instead of queueing.
    pub max_reliable_backlog: usize,
    /// Requested kernel buffer per UDP socket (halved until the OS accepts it).
    pub socket_buffer: usize,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            idle_timeout: Duration::from_secs(10),
            keep_alive: Duration::from_secs(1),
            max_reliable_backlog: 2 << 20,
            socket_buffer: 4 << 20,
        }
    }
}

/// Server certificate: PEM files, or a self-signed one for `self_signed_names` when no files are given.
#[derive(Clone, Debug, Default)]
pub struct ServerTls {
    pub cert_pem: Option<PathBuf>,
    pub key_pem: Option<PathBuf>,
    pub self_signed_names: Vec<String>,
}

/// How a client checks the server certificate.
#[derive(Clone, Debug)]
pub enum ClientVerify {
    /// The OS trust store, and the host name.
    System,
    /// A CA from a PEM file, and the host name.
    Ca(PathBuf),
    /// SHA-256 of the server's leaf certificate (fits self-signed servers); the name is not checked.
    Pinned([u8; 32]),
    /// No check at all. Development only.
    Insecure,
}

/// Game transport profile, copied from the owner's PubSubTest testbed (`pubsub-net`), where it was measured.
///
/// quinn's defaults target bulk web transfers (1.25 MB per stream, unlimited connection window, ~1 MiB of
/// datagram buffering each way, Cubic, 333 ms initial RTT). Games send small frequent messages and prefer
/// fresh state, so: BBR (short queues, no window cut on isolated loss); a 15 ms initial RTT; 64 KiB out /
/// 128 KiB in of datagrams (stale state dropped, not delivered late); bounded windows (256 KiB per stream,
/// 4 MiB per connection, 2 MiB unsent). Immediate ACKs: the ACK-frequency extension cost 15-20% CPU.
fn transport(settings: &Settings) -> Result<quinn::TransportConfig, Error> {
    let mut t = quinn::TransportConfig::default();
    t.congestion_controller_factory(Arc::new(quinn::congestion::BbrConfig::default()))
        .initial_rtt(Duration::from_millis(15))
        .datagram_send_buffer_size(64 * 1024)
        .datagram_receive_buffer_size(Some(128 * 1024))
        .stream_receive_window(quinn::VarInt::from_u32(256 * 1024))
        .receive_window(quinn::VarInt::from_u32(4 << 20))
        .send_window(2 << 20)
        .keep_alive_interval(Some(settings.keep_alive))
        .max_idle_timeout(Some(
            settings
                .idle_timeout
                .try_into()
                .map_err(|_| Error::Config("idle_timeout out of range".into()))?,
        ))
        // The control stream plus one stream per reliable channel (0..=254).
        .max_concurrent_uni_streams(256u32.into())
        .max_concurrent_bidi_streams(0u8.into());
    Ok(t)
}

/// A UDP socket with kernel buffers as close to `buffer_bytes` as the OS allows. Default buffers (under
/// 1 MiB) overflow under load and the losses throttle congestion control. Some systems refuse sizes above
/// their cap instead of clamping, so the size is halved until accepted.
pub fn udp_socket(addr: SocketAddr, buffer_bytes: usize) -> std::io::Result<std::net::UdpSocket> {
    let socket = Socket::new(Domain::for_address(addr), Type::DGRAM, Some(Protocol::UDP))?;
    for set in [Socket::set_recv_buffer_size, Socket::set_send_buffer_size] {
        let mut size = buffer_bytes;
        while size >= 64 * 1024 && set(&socket, size).is_err() {
            size /= 2;
        }
    }
    socket.bind(&addr.into())?;
    Ok(socket.into())
}

// shortcut: ring has no post-quantum key exchange (deprecated since rustls 0.23.48); aws-lc-rs has it but
// needs cmake (and NASM on Windows) in every build. Switch when PQ matters or rustls drops ring.
#[allow(deprecated)]
fn provider() -> Arc<CryptoProvider> {
    Arc::new(rustls::crypto::ring::default_provider())
}

fn tls_err(e: impl std::fmt::Display) -> Error {
    Error::Tls(e.to_string())
}

/// The quinn server config and the leaf certificate (clients may pin its SHA-256).
pub fn server_config(
    tls: &ServerTls,
    settings: &Settings,
) -> Result<(quinn::ServerConfig, CertificateDer<'static>), Error> {
    let (chain, key) = match (&tls.cert_pem, &tls.key_pem) {
        (Some(cert), Some(key)) => {
            let chain = CertificateDer::pem_file_iter(cert)
                .map_err(tls_err)?
                .collect::<Result<Vec<_>, _>>()
                .map_err(tls_err)?;
            (chain, PrivateKeyDer::from_pem_file(key).map_err(tls_err)?)
        }
        (None, None) => {
            let ck = rcgen::generate_simple_self_signed(tls.self_signed_names.clone())
                .map_err(tls_err)?;
            let key = PrivatePkcs8KeyDer::from(ck.signing_key.serialize_der());
            (vec![ck.cert.der().clone()], key.into())
        }
        _ => {
            return Err(Error::Tls(
                "give both a certificate and a key, or neither".into(),
            ));
        }
    };
    let leaf = chain
        .first()
        .cloned()
        .ok_or_else(|| Error::Tls("empty certificate chain".into()))?;
    let mut crypto = rustls::ServerConfig::builder_with_provider(provider())
        .with_protocol_versions(&[&rustls::version::TLS13])
        .map_err(tls_err)?
        .with_no_client_auth()
        .with_single_cert(chain, key)
        .map_err(tls_err)?;
    crypto.alpn_protocols = vec![ALPN.to_vec()];
    // 0-RTT data is replayable; game traffic is not safe to replay.
    crypto.max_early_data_size = 0;
    let mut server = quinn::ServerConfig::with_crypto(Arc::new(
        QuicServerConfig::try_from(crypto).map_err(tls_err)?,
    ));
    server.transport_config(Arc::new(transport(settings)?));
    Ok((server, leaf))
}

pub fn client_config(
    verify: &ClientVerify,
    settings: &Settings,
) -> Result<quinn::ClientConfig, Error> {
    let builder = rustls::ClientConfig::builder_with_provider(provider())
        .with_protocol_versions(&[&rustls::version::TLS13])
        .map_err(tls_err)?;
    let mut crypto = match verify {
        ClientVerify::System => builder
            .with_platform_verifier()
            .map_err(tls_err)?
            .with_no_client_auth(),
        ClientVerify::Ca(path) => {
            let mut roots = rustls::RootCertStore::empty();
            for cert in CertificateDer::pem_file_iter(path).map_err(tls_err)? {
                roots.add(cert.map_err(tls_err)?).map_err(tls_err)?;
            }
            builder.with_root_certificates(roots).with_no_client_auth()
        }
        ClientVerify::Pinned(pin) => fingerprint(builder, Some(*pin)),
        ClientVerify::Insecure => fingerprint(builder, None),
    };
    crypto.alpn_protocols = vec![ALPN.to_vec()];
    let mut client = quinn::ClientConfig::new(Arc::new(
        QuicClientConfig::try_from(crypto).map_err(tls_err)?,
    ));
    client.transport_config(Arc::new(transport(settings)?));
    Ok(client)
}

fn fingerprint(
    builder: rustls::ConfigBuilder<rustls::ClientConfig, rustls::WantsVerifier>,
    pin: Option<[u8; 32]>,
) -> rustls::ClientConfig {
    builder
        .dangerous()
        .with_custom_certificate_verifier(Arc::new(Fingerprint {
            pin,
            provider: provider(),
        }))
        .with_no_client_auth()
}

/// Accepts the server's leaf certificate by SHA-256 (or anything, with no pin). Handshake signatures are
/// still verified, so the server must hold the certificate's private key.
#[derive(Debug)]
struct Fingerprint {
    pin: Option<[u8; 32]>,
    provider: Arc<CryptoProvider>,
}

impl ServerCertVerifier for Fingerprint {
    fn verify_server_cert(
        &self,
        end_entity: &CertificateDer<'_>,
        _intermediates: &[CertificateDer<'_>],
        _server_name: &ServerName<'_>,
        _ocsp_response: &[u8],
        _now: UnixTime,
    ) -> Result<ServerCertVerified, rustls::Error> {
        match self.pin {
            Some(pin) if sha256(end_entity) != pin => Err(rustls::Error::General(
                "server certificate does not match the pinned SHA-256".into(),
            )),
            _ => Ok(ServerCertVerified::assertion()),
        }
    }

    fn verify_tls12_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        verify_tls12_signature(
            message,
            cert,
            dss,
            &self.provider.signature_verification_algorithms,
        )
    }

    fn verify_tls13_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        verify_tls13_signature(
            message,
            cert,
            dss,
            &self.provider.signature_verification_algorithms,
        )
    }

    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        self.provider
            .signature_verification_algorithms
            .supported_schemes()
    }
}

pub fn sha256(der: &[u8]) -> [u8; 32] {
    let mut out = [0; 32];
    out.copy_from_slice(ring::digest::digest(&ring::digest::SHA256, der).as_ref());
    out
}

pub fn to_hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

/// Parses 64 hex digits; `:` and spaces are ignored, case-insensitive (as browsers and openssl print them).
pub fn parse_sha256_hex(s: &str) -> Option<[u8; 32]> {
    let digits: Vec<u8> = s.bytes().filter(|b| !matches!(b, b':' | b' ')).collect();
    if digits.len() != 64 {
        return None;
    }
    let mut out = [0; 32];
    for (o, pair) in out.iter_mut().zip(digits.chunks(2)) {
        *o = u8::from_str_radix(std::str::from_utf8(pair).ok()?, 16).ok()?;
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hex_round_trip() {
        let d = sha256(b"x");
        assert_eq!(parse_sha256_hex(&to_hex(&d)), Some(d));
        let colons: Vec<String> = d.iter().map(|b| format!("{b:02X}")).collect();
        assert_eq!(parse_sha256_hex(&colons.join(":")), Some(d));
        assert_eq!(parse_sha256_hex("abc"), None);
        assert_eq!(parse_sha256_hex(&"zz".repeat(32)), None);
    }

    #[test]
    fn half_given_cert_is_an_error() {
        let tls = ServerTls {
            cert_pem: Some("a.pem".into()),
            ..Default::default()
        };
        assert!(matches!(
            server_config(&tls, &Settings::default()),
            Err(Error::Tls(_))
        ));
    }
}
