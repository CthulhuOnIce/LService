//! Minimal WebAuthn relying party for a single owner.
//!
//! Supports "none" attestation (we trust the authenticator the owner registers while already
//! logged in) and ES256 / RS256 / EdDSA credential keys. Verification follows WebAuthn L2 §7.1/§7.2:
//! client data type, challenge and origin, RP ID hash, user-presence flag, signature, and
//! a non-decreasing signature counter.
use anyhow::{anyhow, bail, Context, Result};
use base64::{engine::general_purpose::URL_SAFE_NO_PAD as B64, Engine};
use ciborium::value::Value;
use serde::Deserialize;
use sha2::{Digest, Sha256};

#[derive(Deserialize)]
struct ClientData {
    #[serde(rename = "type")]
    typ: String,
    challenge: String,
    origin: String,
}

pub struct AuthData<'a> {
    pub rp_id_hash: &'a [u8],
    pub flags: u8,
    pub sign_count: u32,
    pub cred_id: Option<Vec<u8>>,
    pub cose_key: Option<Vec<u8>>,
}

pub fn parse_auth_data(d: &[u8]) -> Result<AuthData<'_>> {
    if d.len() < 37 {
        bail!("authenticator data too short");
    }
    let flags = d[32];
    let sign_count = u32::from_be_bytes([d[33], d[34], d[35], d[36]]);
    let mut cred_id = None;
    let mut cose_key = None;
    if flags & 0x40 != 0 {
        // attested credential data: aaguid(16) len(2) id(len) key(cbor)
        let rest = &d[37..];
        if rest.len() < 18 {
            bail!("attested credential data too short");
        }
        let len = u16::from_be_bytes([rest[16], rest[17]]) as usize;
        let id = rest.get(18..18 + len).ok_or_else(|| anyhow!("bad credential id length"))?;
        let key_bytes = &rest[18 + len..];
        // The COSE key is a CBOR map; re-serialize only that first item (extensions may follow).
        let v: Value = ciborium::from_reader(key_bytes).context("cose key")?;
        let mut out = Vec::new();
        ciborium::into_writer(&v, &mut out)?;
        cred_id = Some(id.to_vec());
        cose_key = Some(out);
    }
    Ok(AuthData { rp_id_hash: &d[..32], flags, sign_count, cred_id, cose_key })
}

fn check_client_data(raw: &[u8], typ: &str, challenge: &str, origin: &str) -> Result<()> {
    let cd: ClientData = serde_json::from_slice(raw).context("clientDataJSON")?;
    if cd.typ != typ {
        bail!("unexpected client data type");
    }
    if cd.challenge.trim_end_matches('=') != challenge.trim_end_matches('=') {
        bail!("challenge mismatch");
    }
    if cd.origin != origin {
        bail!("origin mismatch ({} != {})", cd.origin, origin);
    }
    Ok(())
}

pub struct Registered {
    pub cred_id: String,
    pub cose_key: Vec<u8>,
    pub sign_count: u32,
}

/// Verify a `navigator.credentials.create()` response.
pub fn finish_registration(
    client_data_b64: &str,
    attestation_object_b64: &str,
    challenge: &str,
    origin: &str,
    rp_id: &str,
) -> Result<Registered> {
    let cd = B64.decode(client_data_b64.trim_end_matches('='))?;
    check_client_data(&cd, "webauthn.create", challenge, origin)?;
    let att = B64.decode(attestation_object_b64.trim_end_matches('='))?;
    let v: Value = ciborium::from_reader(att.as_slice()).context("attestationObject")?;
    let map = v.as_map().ok_or_else(|| anyhow!("attestationObject not a map"))?;
    let auth_data = map
        .iter()
        .find(|(k, _)| k.as_text() == Some("authData"))
        .and_then(|(_, v)| v.as_bytes())
        .ok_or_else(|| anyhow!("no authData"))?;
    let ad = parse_auth_data(auth_data)?;
    if ad.rp_id_hash != Sha256::digest(rp_id.as_bytes()).as_slice() {
        bail!("rp id hash mismatch");
    }
    if ad.flags & 0x01 == 0 {
        bail!("user not present");
    }
    let cred_id = ad.cred_id.ok_or_else(|| anyhow!("no credential data"))?;
    let key = ad.cose_key.ok_or_else(|| anyhow!("no credential key"))?;
    // make sure we can actually use the key
    CoseKey::parse(&key)?;
    Ok(Registered { cred_id: B64.encode(cred_id), cose_key: key, sign_count: ad.sign_count })
}

/// Verify a `navigator.credentials.get()` response. Returns the new signature counter.
#[allow(clippy::too_many_arguments)]
pub fn finish_assertion(
    client_data_b64: &str,
    authenticator_data_b64: &str,
    signature_b64: &str,
    challenge: &str,
    origin: &str,
    rp_id: &str,
    cose_key: &[u8],
    stored_count: u32,
) -> Result<u32> {
    let cd = B64.decode(client_data_b64.trim_end_matches('='))?;
    check_client_data(&cd, "webauthn.get", challenge, origin)?;
    let auth = B64.decode(authenticator_data_b64.trim_end_matches('='))?;
    let ad = parse_auth_data(&auth)?;
    if ad.rp_id_hash != Sha256::digest(rp_id.as_bytes()).as_slice() {
        bail!("rp id hash mismatch");
    }
    if ad.flags & 0x01 == 0 {
        bail!("user not present");
    }
    if ad.sign_count != 0 && ad.sign_count <= stored_count {
        bail!("signature counter did not increase (cloned authenticator?)");
    }
    let sig = B64.decode(signature_b64.trim_end_matches('='))?;
    let mut msg = auth.clone();
    msg.extend_from_slice(&Sha256::digest(&cd));
    CoseKey::parse(cose_key)?.verify(&msg, &sig)?;
    Ok(ad.sign_count)
}

pub enum CoseKey {
    Es256(p256::ecdsa::VerifyingKey),
    Rs256(rsa::RsaPublicKey),
    EdDsa(ed25519_dalek::VerifyingKey),
}

impl CoseKey {
    pub fn parse(bytes: &[u8]) -> Result<Self> {
        let v: Value = ciborium::from_reader(bytes)?;
        let map = v.as_map().ok_or_else(|| anyhow!("cose key not a map"))?;
        let get = |label: i64| -> Option<&Value> {
            map.iter().find(|(k, _)| k.as_integer().map(i128::from) == Some(label as i128)).map(|(_, v)| v)
        };
        let alg = get(3).and_then(|v| v.as_integer()).map(i128::from).ok_or_else(|| anyhow!("no alg"))?;
        match alg {
            -7 => {
                let x = get(-2).and_then(|v| v.as_bytes()).ok_or_else(|| anyhow!("no x"))?;
                let y = get(-3).and_then(|v| v.as_bytes()).ok_or_else(|| anyhow!("no y"))?;
                let mut sec1 = vec![4u8];
                sec1.extend_from_slice(x);
                sec1.extend_from_slice(y);
                Ok(CoseKey::Es256(p256::ecdsa::VerifyingKey::from_sec1_bytes(&sec1)?))
            }
            -257 => {
                let n = get(-1).and_then(|v| v.as_bytes()).ok_or_else(|| anyhow!("no n"))?;
                let e = get(-2).and_then(|v| v.as_bytes()).ok_or_else(|| anyhow!("no e"))?;
                Ok(CoseKey::Rs256(rsa::RsaPublicKey::new(
                    rsa::BigUint::from_bytes_be(n),
                    rsa::BigUint::from_bytes_be(e),
                )?))
            }
            -8 => {
                let x = get(-2).and_then(|v| v.as_bytes()).ok_or_else(|| anyhow!("no x"))?;
                let arr: [u8; 32] = x.as_slice().try_into().map_err(|_| anyhow!("bad ed25519 key"))?;
                Ok(CoseKey::EdDsa(ed25519_dalek::VerifyingKey::from_bytes(&arr)?))
            }
            other => bail!("unsupported COSE algorithm {other}"),
        }
    }

    pub fn verify(&self, msg: &[u8], sig: &[u8]) -> Result<()> {
        match self {
            CoseKey::Es256(k) => {
                use p256::ecdsa::signature::Verifier;
                let s = p256::ecdsa::Signature::from_der(sig)?;
                k.verify(msg, &s)?;
            }
            CoseKey::Rs256(k) => {
                let hashed = Sha256::digest(msg);
                k.verify(rsa::Pkcs1v15Sign::new::<Sha256>(), &hashed, sig)?;
            }
            CoseKey::EdDsa(k) => {
                use ed25519_dalek::Verifier;
                let s = ed25519_dalek::Signature::from_slice(sig)?;
                k.verify(msg, &s)?;
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use p256::ecdsa::{signature::Signer, SigningKey};

    fn cose_es256(vk: &p256::ecdsa::VerifyingKey) -> Vec<u8> {
        let pt = vk.to_encoded_point(false);
        let m = Value::Map(vec![
            (Value::Integer(1.into()), Value::Integer(2.into())),
            (Value::Integer(3.into()), Value::Integer((-7).into())),
            (Value::Integer((-1).into()), Value::Integer(1.into())),
            (Value::Integer((-2).into()), Value::Bytes(pt.x().unwrap().to_vec())),
            (Value::Integer((-3).into()), Value::Bytes(pt.y().unwrap().to_vec())),
        ]);
        let mut out = vec![];
        ciborium::into_writer(&m, &mut out).unwrap();
        out
    }

    #[test]
    fn register_and_assert_es256() {
        let sk = SigningKey::random(&mut rand::thread_rng());
        let vk = *sk.verifying_key();
        let rp = "pc.example.ts.net";
        let origin = "https://pc.example.ts.net";
        let chal = "abc123";
        // registration
        let mut auth = Sha256::digest(rp.as_bytes()).to_vec();
        auth.push(0x41); // UP + AT
        auth.extend_from_slice(&0u32.to_be_bytes());
        auth.extend_from_slice(&[0u8; 16]);
        let cred = b"cred-1";
        auth.extend_from_slice(&(cred.len() as u16).to_be_bytes());
        auth.extend_from_slice(cred);
        auth.extend_from_slice(&cose_es256(&vk));
        let att = Value::Map(vec![
            (Value::Text("fmt".into()), Value::Text("none".into())),
            (Value::Text("attStmt".into()), Value::Map(vec![])),
            (Value::Text("authData".into()), Value::Bytes(auth)),
        ]);
        let mut att_bytes = vec![];
        ciborium::into_writer(&att, &mut att_bytes).unwrap();
        let cd = format!(r#"{{"type":"webauthn.create","challenge":"{chal}","origin":"{origin}"}}"#);
        let reg = finish_registration(&B64.encode(cd), &B64.encode(&att_bytes), chal, origin, rp).unwrap();
        assert_eq!(reg.cred_id, B64.encode(cred));

        // assertion
        let mut ad = Sha256::digest(rp.as_bytes()).to_vec();
        ad.push(0x05);
        ad.extend_from_slice(&7u32.to_be_bytes());
        let cd = format!(r#"{{"type":"webauthn.get","challenge":"{chal}","origin":"{origin}"}}"#);
        let mut msg = ad.clone();
        msg.extend_from_slice(&Sha256::digest(cd.as_bytes()));
        let sig: p256::ecdsa::Signature = sk.sign(&msg);
        let n = finish_assertion(
            &B64.encode(&cd),
            &B64.encode(&ad),
            &B64.encode(sig.to_der().as_bytes()),
            chal,
            origin,
            rp,
            &reg.cose_key,
            0,
        )
        .unwrap();
        assert_eq!(n, 7);
        // replayed counter is rejected
        assert!(finish_assertion(&B64.encode(&cd), &B64.encode(&ad), &B64.encode(sig.to_der().as_bytes()), chal, origin, rp, &reg.cose_key, 7).is_err());
        // wrong origin rejected
        assert!(finish_assertion(&B64.encode(&cd), &B64.encode(&ad), &B64.encode(sig.to_der().as_bytes()), chal, "https://evil", rp, &reg.cose_key, 0).is_err());
    }
}
