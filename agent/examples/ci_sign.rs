//! CI helper for testing self-update where the `minisign` tool isn't installed (Windows):
//! signs FILE with a fresh throwaway key, writes FILE.minisig and prints the public key.
//!     cargo run --example ci_sign -- FILE
fn main() {
    let path = std::env::args().nth(1).expect("usage: ci_sign FILE");
    let data = std::fs::read(&path).expect("read file");
    let kp = minisign::KeyPair::generate_unencrypted_keypair().expect("generate key");
    let sig = minisign::sign(Some(&kp.pk), &kp.sk, std::io::Cursor::new(data), None, None).expect("sign");
    std::fs::write(format!("{path}.minisig"), sig.into_string()).expect("write signature");
    println!("{}", kp.pk.to_base64());
}
