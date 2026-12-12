//! The certificates behind the relay, kept in the hub's state folder next
//! to its CA:
//!
//! - `relay.key`, `relay.pem`: the key the hub logs in to AWS IoT with, and
//!   its certificate (common name `<hub id>-hub`), signed by the hub CA. Made
//!   once; the key never leaves the hub. Terraform registers the
//!   certificate.
//! - `verification.json`: the registration code and the verification
//!   certificate made for it, so asking again with the same code gives the
//!   same certificate (and Terraform sees no change).
//!
//! `hub remote certs` prints what Terraform needs: [`AwsCerts`].

use std::path::Path;

use anyhow::{Context, Result};
use rcgen::{KeyPair, PKCS_ECDSA_P256_SHA256};
use rustls::pki_types::pem::PemObject;
use rustls::pki_types::{CertificateDer, PrivateKeyDer};
use serde::{Deserialize, Serialize};

use crate::pairing::{HubCa, write_private};

/// What Terraform (`terraform/remote/`) needs from the hub. Certificates
/// only, nothing secret.
#[derive(Debug, Serialize)]
pub struct AwsCerts {
    pub hub_id: String,
    pub ca_pem: String,
    pub verification_pem: String,
    pub hub_relay_cert_pem: String,
}

#[derive(Serialize, Deserialize)]
struct Verification {
    code: String,
    pem: String,
}

/// The hub's MQTT client id, which is also its AWS IoT thing name and its
/// relay certificate's common name.
pub fn client_id(hub_id: &str) -> String {
    format!("{hub_id}-hub")
}

/// The relay certificate (PEM), made with its key the first time.
fn relay_cert(dir: &Path, ca: &HubCa) -> Result<String> {
    let cert_path = dir.join("relay.pem");
    if cert_path.exists() {
        return std::fs::read_to_string(&cert_path)
            .with_context(|| format!("reading {}", cert_path.display()));
    }
    let key = KeyPair::generate_for(&PKCS_ECDSA_P256_SHA256).context("making the relay key")?;
    let cert = ca.sign_relay(&client_id(&ca.id()), &key)?;
    // The key first: a certificate with no key would look finished. No log:
    // `hub remote certs` prints JSON on stdout, where the logs go too.
    write_private(&dir.join("relay.key"), key.serialize_pem().as_bytes())?;
    write_private(&cert_path, cert.as_bytes())?;
    Ok(cert)
}

/// What Terraform needs, for the AWS account whose registration code is
/// `registration_code`.
pub fn for_aws(dir: &Path, ca: &HubCa, registration_code: &str) -> Result<AwsCerts> {
    let hub_relay_cert_pem = relay_cert(dir, ca)?;
    let path = dir.join("verification.json");
    let saved: Option<Verification> = std::fs::read(&path)
        .ok()
        .and_then(|b| serde_json::from_slice(&b).ok());
    let verification_pem = match saved {
        Some(v) if v.code == registration_code => v.pem,
        _ => {
            let pem = ca.sign_verification(registration_code)?;
            let saved = Verification {
                code: registration_code.into(),
                pem: pem.clone(),
            };
            write_private(&path, &serde_json::to_vec_pretty(&saved)?)?;
            pem
        }
    };
    Ok(AwsCerts {
        hub_id: ca.id(),
        ca_pem: ca.cert_pem(),
        verification_pem,
        hub_relay_cert_pem,
    })
}

/// The relay's certificate chain (its certificate, then the CA's) and key,
/// for logging in to AWS IoT. Fails if `hub remote certs` hasn't made them.
pub fn identity(
    dir: &Path,
    ca: &HubCa,
) -> Result<(Vec<CertificateDer<'static>>, PrivateKeyDer<'static>)> {
    let cert_path = dir.join("relay.pem");
    let cert = CertificateDer::from_pem_file(&cert_path).with_context(|| {
        format!(
            "reading {}: run `hub remote certs` (terraform/remote/apply.ps1 does)",
            cert_path.display()
        )
    })?;
    let key_path = dir.join("relay.key");
    let key = PrivateKeyDer::from_pem_file(&key_path)
        .with_context(|| format!("reading {}", key_path.display()))?;
    Ok((
        vec![cert, CertificateDer::from(ca.cert_der().to_vec())],
        key,
    ))
}

/// The MQTT client id a phone (or the probe) must use: the AWS IoT thing
/// name just-in-time provisioning gives its certificate,
/// `<hub id>-<certificate id>`, where the certificate id is the lowercase
/// hex SHA-256 of its DER. IoT Core's policy lets a certificate connect only
/// under its own thing's name.
pub fn thing_name(hub_id: &str, cert_der: &[u8]) -> String {
    let id: String = ring::digest::digest(&ring::digest::SHA256, cert_der)
        .as_ref()
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect();
    format!("{hub_id}-{id}")
}

/// `hub remote probe`'s identity: a client certificate from the hub CA
/// (`probe.key`, `probe.pem`, made once) and its MQTT client id. It isn't a
/// paired phone, so through the tunnel it can only reach `/api/health`.
pub fn probe_identity(
    dir: &Path,
    ca: &HubCa,
) -> Result<(Vec<CertificateDer<'static>>, PrivateKeyDer<'static>, String)> {
    let cert_path = dir.join("probe.pem");
    let key_path = dir.join("probe.key");
    if !cert_path.exists() {
        let key = KeyPair::generate_for(&PKCS_ECDSA_P256_SHA256)?;
        let cert = ca.sign_relay("probe", &key)?;
        write_private(&key_path, key.serialize_pem().as_bytes())?;
        write_private(&cert_path, cert.as_bytes())?;
    }
    let cert = CertificateDer::from_pem_file(&cert_path)
        .with_context(|| format!("reading {}", cert_path.display()))?;
    let key = PrivateKeyDer::from_pem_file(&key_path)
        .with_context(|| format!("reading {}", key_path.display()))?;
    let client_id = thing_name(&ca.id(), &cert);
    Ok((
        vec![cert, CertificateDer::from(ca.cert_der().to_vec())],
        key,
        client_id,
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn made_once_and_stable_for_the_same_code() {
        let dir = std::env::temp_dir().join(format!("hub-relay-certs-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let ca = HubCa::load_or_create(&dir).unwrap();

        let first = for_aws(&dir, &ca, "code1").unwrap();
        let again = for_aws(&dir, &ca, "code1").unwrap();
        assert_eq!(first.hub_relay_cert_pem, again.hub_relay_cert_pem);
        assert_eq!(first.verification_pem, again.verification_pem);
        assert_eq!(first.hub_id.len(), 16);
        assert!(first.ca_pem.starts_with("-----BEGIN CERTIFICATE-----\n"));

        // Another account's code: a new verification certificate, the same
        // relay certificate.
        let other = for_aws(&dir, &ca, "code2").unwrap();
        assert_ne!(other.verification_pem, first.verification_pem);
        assert_eq!(other.hub_relay_cert_pem, first.hub_relay_cert_pem);

        let (chain, _key) = identity(&dir, &ca).unwrap();
        assert_eq!(chain.len(), 2);
        assert_eq!(&chain[1][..], ca.cert_der());
        // The PEM we print is the CA we have.
        let ca_from_pem = CertificateDer::from_pem_slice(first.ca_pem.as_bytes()).unwrap();
        assert_eq!(&ca_from_pem[..], ca.cert_der());

        std::fs::remove_dir_all(&dir).unwrap();
    }
}
