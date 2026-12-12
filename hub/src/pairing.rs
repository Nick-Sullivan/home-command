//! Pairing phones with the hub, and the certificates behind it.
//!
//! The hub has its own CA, made the first time the hub runs and kept in its
//! state folder. `hub pair <name>` shows a QR code holding the CA's
//! fingerprint (so the phone knows it has the right hub, from the first
//! connection) and a one-time code. The phone sends its public key and the
//! code signed with that key; the hub signs it a client certificate and
//! lists it. From then on the phone shows that certificate on every
//! connection and the hub checks it's still listed: `hub unpair <name>`
//! takes it off.
//!
//! The state folder holds:
//! - `ca.key`, `ca.pem`: the hub CA. The key never leaves the hub.
//! - `phones.json`: the paired phones.
//! - `pairing.json`: the code `hub pair` is waiting with, if any.
//! - `relay.key`, `relay.pem`, `verification.json`: the relay's, see
//!   [`crate::relay::certs`].
//!
//! `hub pair` runs as its own process beside the running hub, so the two
//! share these files rather than memory. Each file is replaced whole.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use anyhow::{Context, Result, bail};
use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use rcgen::{
    BasicConstraints, CertificateParams, DnType, ExtendedKeyUsagePurpose, IsCa, Issuer, KeyPair,
    KeyUsagePurpose, PKCS_ECDSA_P256_SHA256, PublicKeyData, SignatureAlgorithm,
};
use ring::rand::SecureRandom;
use rustls::pki_types::pem::PemObject;
use rustls::pki_types::{CertificateDer, PrivateKeyDer};
use serde::{Deserialize, Serialize};
use tracing::{info, warn};

/// How long a code from `hub pair` works.
pub const CODE_LIFETIME: Duration = Duration::from_secs(10 * 60);

/// Wrong codes before the waiting code is thrown away.
const MAX_WRONG_TRIES: u32 = 5;

const CA_NAME: &str = "Home Command hub CA";

/// base64url SHA-256 of a certificate's DER: how certificates are named, in
/// the QR code, the mDNS record and `phones.json`.
pub fn fingerprint(der: &[u8]) -> String {
    URL_SAFE_NO_PAD.encode(ring::digest::digest(&ring::digest::SHA256, der))
}

fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}

/// DER as PEM, 64 characters a line.
fn pem(label: &str, der: &[u8]) -> String {
    let b64 = base64::engine::general_purpose::STANDARD.encode(der);
    let mut out = format!("-----BEGIN {label}-----\n");
    for line in b64.as_bytes().chunks(64) {
        out.push_str(std::str::from_utf8(line).expect("base64 is ASCII"));
        out.push('\n');
    }
    out.push_str(&format!("-----END {label}-----\n"));
    out
}

/// What the phone signs with its key: proof it holds the key it sends.
pub fn signed_message(code: &str) -> Vec<u8> {
    format!("homecommand-pair:{code}").into_bytes()
}

/// Replaces `path` whole (write then rename), readable only by the hub's
/// user.
pub(crate) fn write_private(path: &Path, bytes: &[u8]) -> Result<()> {
    let tmp = path.with_extension("tmp");
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create(true).truncate(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let mut file = options
        .open(&tmp)
        .with_context(|| format!("writing {}", tmp.display()))?;
    std::io::Write::write_all(&mut file, bytes)?;
    file.sync_all()?;
    drop(file);
    std::fs::rename(&tmp, path).with_context(|| format!("writing {}", path.display()))
}

/// The hub's own certificate authority: it signs the phones' certificates
/// and the hub's HTTPS certificate.
pub struct HubCa {
    cert_der: Vec<u8>,
    issuer: Issuer<'static, KeyPair>,
}

/// The CA's fields. The certificate is made from these once; after that
/// the issuer is rebuilt from them and the saved key, which gives the same
/// issuer name and key id.
fn ca_params() -> CertificateParams {
    let mut params = CertificateParams::default();
    params.distinguished_name.push(DnType::CommonName, CA_NAME);
    params.is_ca = IsCa::Ca(BasicConstraints::Unconstrained);
    params.key_usages = vec![
        KeyUsagePurpose::KeyCertSign,
        KeyUsagePurpose::CrlSign,
        KeyUsagePurpose::DigitalSignature,
    ];
    params
}

impl HubCa {
    /// The CA in `dir`, made (with `dir`) if there isn't one. Only the
    /// running hub makes it, so two processes never race to.
    pub fn load_or_create(dir: &Path) -> Result<Self> {
        if dir.join("ca.key").exists() {
            return Self::load(dir);
        }
        std::fs::create_dir_all(dir).with_context(|| format!("creating {}", dir.display()))?;
        let key =
            KeyPair::generate_for(&PKCS_ECDSA_P256_SHA256).context("making the hub CA key")?;
        let cert = ca_params().self_signed(&key)?;
        // The certificate first: a key with no certificate would look like
        // a finished CA to the next start.
        write_private(&dir.join("ca.pem"), cert.pem().as_bytes())?;
        write_private(&dir.join("ca.key"), key.serialize_pem().as_bytes())?;
        info!(dir = %dir.display(), fingerprint = %fingerprint(cert.der()), "made the hub CA");
        Ok(Self {
            cert_der: cert.der().to_vec(),
            issuer: Issuer::new(ca_params(), key),
        })
    }

    /// The CA the hub made in `dir`.
    pub fn load(dir: &Path) -> Result<Self> {
        let key_path = dir.join("ca.key");
        let key_pem = std::fs::read_to_string(&key_path).with_context(|| {
            format!(
                "reading {}: the hub makes it the first time it runs",
                key_path.display()
            )
        })?;
        let key = KeyPair::from_pem(&key_pem).context("reading the hub CA key")?;
        let cert_path = dir.join("ca.pem");
        let cert = CertificateDer::from_pem_file(&cert_path)
            .with_context(|| format!("reading {}", cert_path.display()))?;
        Ok(Self {
            cert_der: cert.to_vec(),
            issuer: Issuer::new(ca_params(), key),
        })
    }

    pub fn cert_der(&self) -> &[u8] {
        &self.cert_der
    }

    pub fn fingerprint(&self) -> String {
        fingerprint(&self.cert_der)
    }

    /// The hub's id for the relay: 16 hex digits of the CA's SHA-256. It
    /// names the hub's MQTT topics and AWS IoT things, which want plain
    /// characters (the [`fingerprint`] has `-` and `_`).
    pub fn id(&self) -> String {
        ring::digest::digest(&ring::digest::SHA256, &self.cert_der).as_ref()[..8]
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect()
    }

    /// The CA certificate as PEM.
    pub fn cert_pem(&self) -> String {
        pem("CERTIFICATE", &self.cert_der)
    }

    /// A client certificate called `name` for the hub's own `key`: the one
    /// the hub logs in to the relay with. Returns PEM.
    pub fn sign_relay(&self, name: &str, key: &KeyPair) -> Result<String> {
        let mut params = CertificateParams::default();
        params.distinguished_name.push(DnType::CommonName, name);
        params.key_usages = vec![KeyUsagePurpose::DigitalSignature];
        params.extended_key_usages = vec![ExtendedKeyUsagePurpose::ClientAuth];
        Ok(params.signed_by(key, &self.issuer)?.pem())
    }

    /// AWS IoT's proof that whoever registers the CA holds its key: a
    /// certificate whose common name is the account's registration code,
    /// signed by the CA. Its own key is thrown away. Returns PEM.
    pub fn sign_verification(&self, registration_code: &str) -> Result<String> {
        let key = KeyPair::generate_for(&PKCS_ECDSA_P256_SHA256)?;
        let mut params = CertificateParams::default();
        params
            .distinguished_name
            .push(DnType::CommonName, registration_code);
        Ok(params.signed_by(&key, &self.issuer)?.pem())
    }

    /// The HTTPS server config: a fresh certificate for the hub, signed by
    /// the CA, and client certificates checked against the CA. A
    /// connection without one still gets through the handshake, so a phone
    /// can pair; [`crate::api`] decides what it may do.
    pub fn server_config(&self) -> Result<rustls::ServerConfig> {
        let key = KeyPair::generate_for(&PKCS_ECDSA_P256_SHA256)?;
        // The phone checks the chain against the CA it pinned, not the
        // name: the hub's address changes.
        let mut params = CertificateParams::new(vec!["hub.local".into(), "localhost".into()])?;
        params
            .distinguished_name
            .push(DnType::CommonName, "Home Command hub");
        params.extended_key_usages = vec![ExtendedKeyUsagePurpose::ServerAuth];
        let cert = params.signed_by(&key, &self.issuer)?;

        // ring, as reqwest already uses: aws-lc (rustls' post-quantum
        // default) needs CMake and NASM to build on Windows.
        #[allow(deprecated)]
        let provider = Arc::new(rustls::crypto::ring::default_provider());
        let mut roots = rustls::RootCertStore::empty();
        roots.add(CertificateDer::from(self.cert_der.clone()))?;
        let verifier = rustls::server::WebPkiClientVerifier::builder_with_provider(
            Arc::new(roots),
            provider.clone(),
        )
        .allow_unauthenticated()
        .build()?;
        let mut config = rustls::ServerConfig::builder_with_provider(provider)
            .with_safe_default_protocol_versions()?
            .with_client_cert_verifier(verifier)
            .with_single_cert(
                vec![
                    cert.der().clone(),
                    CertificateDer::from(self.cert_der.clone()),
                ],
                PrivateKeyDer::Pkcs8(key.serialize_der().into()),
            )?;
        config.alpn_protocols = vec![b"http/1.1".to_vec()];
        Ok(config)
    }

    /// A client certificate for `name`'s key.
    fn sign_phone(&self, name: &str, key: &P256PublicKey) -> Result<Vec<u8>> {
        let mut params = CertificateParams::default();
        params.distinguished_name.push(DnType::CommonName, name);
        params.key_usages = vec![KeyUsagePurpose::DigitalSignature];
        params.extended_key_usages = vec![ExtendedKeyUsagePurpose::ClientAuth];
        Ok(params.signed_by(key, &self.issuer)?.der().to_vec())
    }
}

/// An EC P-256 public key, as the Android Keystore gives it.
struct P256PublicKey {
    /// The uncompressed point: 0x04, x, y.
    point: Vec<u8>,
}

/// A P-256 SubjectPublicKeyInfo is this header then the 65-byte point.
const P256_SPKI_HEADER: [u8; 26] = [
    0x30, 0x59, 0x30, 0x13, 0x06, 0x07, 0x2a, 0x86, 0x48, 0xce, 0x3d, 0x02, 0x01, 0x06, 0x08, 0x2a,
    0x86, 0x48, 0xce, 0x3d, 0x03, 0x01, 0x07, 0x03, 0x42, 0x00,
];

impl P256PublicKey {
    /// From DER SubjectPublicKeyInfo (Java's `PublicKey.getEncoded()`).
    fn from_spki(der: &[u8]) -> Option<Self> {
        let point = der.strip_prefix(&P256_SPKI_HEADER)?;
        (point.len() == 65 && point[0] == 0x04).then(|| Self {
            point: point.to_vec(),
        })
    }

    /// Checks `signature` (ASN.1 DER, as Java's `SHA256withECDSA` makes
    /// it) over `message`. Also proves the point is on the curve.
    fn verify(&self, message: &[u8], signature: &[u8]) -> bool {
        ring::signature::UnparsedPublicKey::new(
            &ring::signature::ECDSA_P256_SHA256_ASN1,
            &self.point,
        )
        .verify(message, signature)
        .is_ok()
    }
}

impl PublicKeyData for P256PublicKey {
    fn der_bytes(&self) -> &[u8] {
        &self.point
    }

    fn algorithm(&self) -> &'static SignatureAlgorithm {
        &PKCS_ECDSA_P256_SHA256
    }
}

/// A paired phone.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Phone {
    /// Given to `hub pair`, e.g. `nick-pixel`.
    pub name: String,
    /// Of its certificate.
    pub fingerprint: String,
    /// Unix seconds.
    pub paired_at: u64,
}

#[derive(Default, Serialize, Deserialize)]
struct PhoneList {
    phones: Vec<Phone>,
}

/// The paired phones in `dir`; none if it has no list yet.
pub fn phones(dir: &Path) -> Result<Vec<Phone>> {
    let path = dir.join("phones.json");
    match std::fs::read(&path) {
        Ok(bytes) => {
            let list: PhoneList = serde_json::from_slice(&bytes)
                .with_context(|| format!("reading {}", path.display()))?;
            Ok(list.phones)
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Vec::new()),
        Err(e) => Err(e).with_context(|| format!("reading {}", path.display())),
    }
}

fn save_phones(dir: &Path, phones: Vec<Phone>) -> Result<()> {
    let text = serde_json::to_vec_pretty(&PhoneList { phones })?;
    write_private(&dir.join("phones.json"), &text)
}

/// Lists `phone`, replacing any phone of the same name (so re-pairing a
/// phone revokes its old certificate).
fn add_phone(dir: &Path, phone: Phone) -> Result<()> {
    let mut list = phones(dir)?;
    list.retain(|p| p.name != phone.name);
    list.push(phone);
    save_phones(dir, list)
}

/// Takes the phone called `name` off the list; false if there wasn't one.
pub fn remove_phone(dir: &Path, name: &str) -> Result<bool> {
    let mut list = phones(dir)?;
    let before = list.len();
    list.retain(|p| p.name != name);
    if list.len() == before {
        return Ok(false);
    }
    save_phones(dir, list)?;
    Ok(true)
}

/// The code `hub pair` is waiting with.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Waiting {
    /// What the phone will be listed as.
    pub name: String,
    pub code: String,
    /// Unix seconds.
    pub expires_at: u64,
    #[serde(default)]
    pub wrong_tries: u32,
}

/// Starts waiting for a phone called `name` with a new code, replacing any
/// code already waiting.
pub fn start_waiting(dir: &Path, name: &str, lifetime: Duration) -> Result<Waiting> {
    let mut bytes = [0u8; 16];
    ring::rand::SystemRandom::new()
        .fill(&mut bytes)
        .map_err(|_| anyhow::anyhow!("no randomness for the pairing code"))?;
    let waiting = Waiting {
        name: name.to_string(),
        code: URL_SAFE_NO_PAD.encode(bytes),
        expires_at: now() + lifetime.as_secs(),
        wrong_tries: 0,
    };
    save_waiting(dir, &waiting)?;
    Ok(waiting)
}

/// The code waiting in `dir`, if any (expired or not).
pub fn waiting(dir: &Path) -> Result<Option<Waiting>> {
    let path = dir.join("pairing.json");
    match std::fs::read(&path) {
        Ok(bytes) => Ok(Some(
            serde_json::from_slice(&bytes)
                .with_context(|| format!("reading {}", path.display()))?,
        )),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e).with_context(|| format!("reading {}", path.display())),
    }
}

fn save_waiting(dir: &Path, waiting: &Waiting) -> Result<()> {
    write_private(&dir.join("pairing.json"), &serde_json::to_vec(waiting)?)
}

/// Stops waiting: the code no longer works.
pub fn stop_waiting(dir: &Path) -> Result<()> {
    match std::fs::remove_file(dir.join("pairing.json")) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e.into()),
        _ => Ok(()),
    }
}

/// The QR code's text. `addresses` are `host:port`s the phone can try
/// before looking for the hub over mDNS.
pub fn link(hub: &str, ca: &str, code: &str, addresses: &[String]) -> String {
    let mut query = url::form_urlencoded::Serializer::new(String::new());
    query
        .append_pair("hub", hub)
        .append_pair("ca", ca)
        .append_pair("code", code);
    for address in addresses {
        query.append_pair("addr", address);
    }
    format!("homecommand://pair?{}", query.finish())
}

/// What the phone sends to `/api/pair`.
#[derive(Debug, Deserialize)]
pub struct PairRequest {
    pub code: String,
    /// base64 DER SubjectPublicKeyInfo of its EC P-256 key.
    pub public_key: String,
    /// base64 DER ECDSA signature of [`signed_message`] with that key.
    pub signature: String,
}

/// What it gets back.
#[derive(Debug, Serialize, Deserialize)]
pub struct PairReply {
    /// What the hub lists it as.
    pub name: String,
    /// base64 DER: its certificate, then the hub CA's.
    pub certificate: String,
    pub ca: String,
}

#[derive(Debug, thiserror::Error)]
pub enum PairError {
    #[error("The hub isn't expecting a phone. Make a new pairing code.")]
    NotWaiting,
    #[error("The pairing code has expired. Make a new one.")]
    Expired,
    #[error("Wrong pairing code.")]
    WrongCode,
    #[error("The phone's key isn't usable.")]
    BadKey,
    #[error("The hub couldn't pair: {0:#}")]
    Hub(#[from] anyhow::Error),
}

/// Pairing as the running hub does it.
pub struct Pairing {
    dir: PathBuf,
    ca: HubCa,
    /// One pairing at a time.
    lock: tokio::sync::Mutex<()>,
}

impl Pairing {
    pub fn new(dir: PathBuf, ca: HubCa) -> Self {
        Self {
            dir,
            ca,
            lock: Default::default(),
        }
    }

    pub fn ca(&self) -> &HubCa {
        &self.ca
    }

    /// Whether the certificate with this fingerprint belongs to a listed
    /// phone. Reads the list each time, so `hub unpair` takes effect on
    /// the next request.
    pub fn is_paired(&self, fingerprint: &str) -> bool {
        match phones(&self.dir) {
            Ok(list) => list.iter().any(|p| p.fingerprint == fingerprint),
            Err(e) => {
                warn!("{e:#}");
                false
            }
        }
    }

    pub async fn pair(&self, request: &PairRequest) -> Result<PairReply, PairError> {
        let _one_at_a_time = self.lock.lock().await;
        let Some(mut waiting) = waiting(&self.dir)? else {
            return Err(PairError::NotWaiting);
        };
        if now() >= waiting.expires_at {
            stop_waiting(&self.dir)?;
            return Err(PairError::Expired);
        }
        if !same(request.code.as_bytes(), waiting.code.as_bytes()) {
            waiting.wrong_tries += 1;
            if waiting.wrong_tries >= MAX_WRONG_TRIES {
                warn!(
                    tries = waiting.wrong_tries,
                    "too many wrong pairing codes; stopped waiting"
                );
                stop_waiting(&self.dir)?;
            } else {
                save_waiting(&self.dir, &waiting)?;
            }
            return Err(PairError::WrongCode);
        }
        let b64 = base64::engine::general_purpose::STANDARD;
        let key = b64
            .decode(&request.public_key)
            .ok()
            .and_then(|der| P256PublicKey::from_spki(&der))
            .ok_or(PairError::BadKey)?;
        let signature = b64
            .decode(&request.signature)
            .map_err(|_| PairError::BadKey)?;
        if !key.verify(&signed_message(&request.code), &signature) {
            return Err(PairError::BadKey);
        }
        let cert = self.ca.sign_phone(&waiting.name, &key)?;
        add_phone(
            &self.dir,
            Phone {
                name: waiting.name.clone(),
                fingerprint: fingerprint(&cert),
                paired_at: now(),
            },
        )?;
        stop_waiting(&self.dir)?;
        info!(phone = %waiting.name, "paired");
        Ok(PairReply {
            name: waiting.name,
            certificate: b64.encode(&cert),
            ca: b64.encode(self.ca.cert_der()),
        })
    }
}

/// Compares in time that doesn't depend on where they differ.
fn same(a: &[u8], b: &[u8]) -> bool {
    a.len() == b.len() && a.iter().zip(b).fold(0u8, |acc, (x, y)| acc | (x ^ y)) == 0
}

/// Fails if `name` won't do as a phone's name.
pub fn check_phone_name(name: &str) -> Result<()> {
    let ok = !name.is_empty()
        && name.len() <= 64
        && name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_');
    if !ok {
        bail!("phone name {name:?}: use letters, digits, - and _ (e.g. nick-pixel)");
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_dir(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("hub-pairing-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        dir
    }

    #[test]
    fn the_ca_is_made_once_then_reloaded() {
        let dir = temp_dir("ca");
        let made = HubCa::load_or_create(&dir).unwrap();
        let loaded = HubCa::load_or_create(&dir).unwrap();
        assert_eq!(made.fingerprint(), loaded.fingerprint());
        // A reloaded CA still signs certificates that chain to the saved one.
        loaded.server_config().unwrap();
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn spki_keys_are_read_and_bad_ones_refused() {
        let key = KeyPair::generate_for(&PKCS_ECDSA_P256_SHA256).unwrap();
        let spki = rcgen::PublicKeyData::subject_public_key_info(&key);
        let parsed = P256PublicKey::from_spki(&spki).unwrap();
        assert_eq!(parsed.point, key.public_key_raw());
        assert!(P256PublicKey::from_spki(&spki[1..]).is_none());
        assert!(P256PublicKey::from_spki(b"not a key").is_none());
    }

    #[test]
    fn links_carry_everything_escaped() {
        let link = link("Home hub", "abc-_", "c0de", &["192.168.1.10:8443".into()]);
        assert_eq!(
            link,
            "homecommand://pair?hub=Home+hub&ca=abc-_&code=c0de&addr=192.168.1.10%3A8443"
        );
    }

    #[test]
    fn phone_names_are_plain() {
        check_phone_name("nick-pixel_2").unwrap();
        for bad in ["", "nick pixel", "../x", &"x".repeat(65)] {
            assert!(check_phone_name(bad).is_err(), "{bad:?}");
        }
    }

    #[test]
    fn repairing_a_name_replaces_it() {
        let dir = temp_dir("phones");
        std::fs::create_dir_all(&dir).unwrap();
        let phone = |name: &str, fp: &str| Phone {
            name: name.into(),
            fingerprint: fp.into(),
            paired_at: 1,
        };
        add_phone(&dir, phone("a", "1")).unwrap();
        add_phone(&dir, phone("b", "2")).unwrap();
        add_phone(&dir, phone("a", "3")).unwrap();
        assert_eq!(phones(&dir).unwrap(), [phone("b", "2"), phone("a", "3")]);
        assert!(remove_phone(&dir, "b").unwrap());
        assert!(!remove_phone(&dir, "b").unwrap());
        assert_eq!(phones(&dir).unwrap(), [phone("a", "3")]);
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
