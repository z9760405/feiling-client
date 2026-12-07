//! Publisher signature on update packages.
//!
//! The server's SHA-256 only proves the download matches what the server lists; whoever controls
//! the server controls both. The signature is made with a key that never leaves the release
//! machine, so a package the publisher did not sign is refused even when the server vouches for it.
//!
//! The signature travels at the end of the package, where every extractor already ignores it:
//!   ZIP     the archive comment (the last field of the file)
//!   tar.gz  one more, empty, gzip member whose comment field holds it
//! Both end with `FEILING-SIG1:` followed by 128 hex digits. What is signed is the text
//!   feiling-client-update-v1\n<platform>\n<version>\n<sha256 of the package as it was before signing>\n
//! so a package signed for another platform or version is refused as well.
//!
//! `scripts/sign-client-update.py` writes this format. This file is compiled into the Windows 10/11
//! and macOS client and, as an identical copy, into the Windows 7 client.

use ring::signature::{UnparsedPublicKey, ED25519};
use sha2::{Digest, Sha256};

/// Ed25519 public keys, 64 hex digits each. The second belongs to a spare key kept offline.
const PUBLISHER_KEYS: &[&str] = &[
    include_str!("../../desktop/shared/update-keys/primary.pub"),
    include_str!("../../desktop/shared/update-keys/backup.pub"),
];

const TAG: &[u8] = b"FEILING-SIG1:";
const TRAILER: usize = TAG.len() + 128;
/// The appended gzip member: 10-byte header with only FCOMMENT set, the comment and its
/// terminator, an empty deflate stream, then CRC-32 and length of nothing.
const GZIP_HEAD: [u8; 10] = [0x1f, 0x8b, 8, 0x10, 0, 0, 0, 0, 0, 0xff];
const GZIP_TAIL: [u8; 11] = [0, 3, 0, 0, 0, 0, 0, 0, 0, 0, 0];

fn unhex(text: &[u8]) -> Option<Vec<u8>> {
    if text.len() % 2 != 0 { return None; }
    text.chunks(2).map(|pair| u8::from_str_radix(std::str::from_utf8(pair).ok()?, 16).ok()).collect()
}

/// Splits a signed package into the SHA-256 of the unsigned package and the signature.
fn split(package: &[u8], gzip: bool) -> Option<(String, Vec<u8>)> {
    let mut hash = Sha256::new();
    let trailer = if gzip {
        let body = package.len().checked_sub(GZIP_HEAD.len() + TRAILER + GZIP_TAIL.len())?;
        let (head, rest) = package[body..].split_at(GZIP_HEAD.len());
        let (trailer, tail) = rest.split_at(TRAILER);
        if head != GZIP_HEAD || tail != GZIP_TAIL { return None; }
        hash.update(&package[..body]);
        trailer
    } else {
        // The comment length is the two bytes before the comment; unsigned packages carry none.
        let body = package.len().checked_sub(TRAILER + 2)?;
        if package[body..body + 2] != (TRAILER as u16).to_le_bytes() { return None; }
        hash.update(&package[..body]);
        hash.update([0u8, 0]);
        &package[body + 2..]
    };
    let signature = unhex(trailer.strip_prefix(TAG)?)?;
    Some((format!("{:x}", hash.finalize()), signature))
}

fn verify_with(keys: &[&str], package: &[u8], gzip: bool, platform: &str, version: &str) -> Result<(), String> {
    let (digest, signature) = split(package, gzip).ok_or("update package carries no publisher signature")?;
    let message = format!("feiling-client-update-v1\n{platform}\n{version}\n{digest}\n");
    let signed = keys.iter().filter_map(|key| unhex(key.trim().as_bytes())).any(|key| {
        key.len() == 32 && UnparsedPublicKey::new(&ED25519, key).verify(message.as_bytes(), &signature).is_ok()
    });
    if signed { Ok(()) } else { Err("update package was not signed by the publisher for this platform and version".into()) }
}

/// Refuses a downloaded package unless the publisher signed it for `platform` and `version`.
pub fn verify_package(path: &std::path::Path, platform: &str, version: &str) -> Result<(), String> {
    let package = std::fs::read(path).map_err(|e| e.to_string())?;
    let gzip = path.extension().is_some_and(|ext| ext == "gz");
    verify_with(PUBLISHER_KEYS, &package, gzip, platform, version)
}

#[cfg(test)]
mod tests {
    use super::*;
    use ring::signature::{Ed25519KeyPair, KeyPair};

    fn hex(bytes: &[u8]) -> String { bytes.iter().map(|b| format!("{b:02x}")).collect() }

    /// Signs the way `scripts/sign-client-update.py` does.
    fn sign(key: &Ed25519KeyPair, unsigned: &[u8], gzip: bool, platform: &str, version: &str) -> Vec<u8> {
        let digest = format!("{:x}", Sha256::digest(unsigned));
        let message = format!("feiling-client-update-v1\n{platform}\n{version}\n{digest}\n");
        let trailer = [TAG, hex(key.sign(message.as_bytes()).as_ref()).as_bytes()].concat();
        if gzip { [unsigned, &GZIP_HEAD, &trailer, &GZIP_TAIL].concat() }
        else { [&unsigned[..unsigned.len() - 2], &(TRAILER as u16).to_le_bytes(), &trailer].concat() }
    }

    fn key(seed: u8) -> (Ed25519KeyPair, String) {
        let pair = Ed25519KeyPair::from_seed_unchecked(&[seed; 32]).unwrap();
        let public = hex(pair.public_key().as_ref());
        (pair, public)
    }

    #[test]
    fn accepts_only_what_the_publisher_signed_for_this_platform_and_version() {
        let (primary, primary_pub) = key(1);
        let (backup, backup_pub) = key(2);
        let (stranger, _) = key(3);
        let keys = [primary_pub.as_str(), backup_pub.as_str()];
        // A ZIP ends with a zero comment length; a gzip stream ends wherever it ends.
        for (gzip, unsigned) in [(false, b"PK...central directory\0\0".to_vec()), (true, b"\x1f\x8b first member".to_vec())] {
            let good = sign(&primary, &unsigned, gzip, "windows", "0.7.38");
            assert!(verify_with(&keys, &good, gzip, "windows", "0.7.38").is_ok());
            assert!(verify_with(&keys, &sign(&backup, &unsigned, gzip, "windows", "0.7.38"), gzip, "windows", "0.7.38").is_ok());

            assert!(verify_with(&keys, &unsigned, gzip, "windows", "0.7.38").is_err(), "unsigned");
            assert!(verify_with(&keys, &sign(&stranger, &unsigned, gzip, "windows", "0.7.38"), gzip, "windows", "0.7.38").is_err(), "foreign key");
            assert!(verify_with(&keys, &good, gzip, "windows", "0.7.39").is_err(), "another version");
            assert!(verify_with(&keys, &good, gzip, "windows7", "0.7.38").is_err(), "another platform");
            let mut altered = good.clone();
            altered[3] ^= 1;
            assert!(verify_with(&keys, &altered, gzip, "windows", "0.7.38").is_err(), "altered content");
            assert!(verify_with(&keys, &good, !gzip, "windows", "0.7.38").is_err(), "wrong container");
        }
    }

    /// The bytes `scripts/client-update-signing.py sign` wrote for an empty ZIP with the seed-1 key
    /// (Ed25519 is deterministic), so the tool and this verifier cannot drift apart unnoticed.
    #[test]
    fn accepts_the_signing_tools_output() {
        let signed = unhex(b"504b0506000000000000000000000000000000008d004645494c494e472d534947313a3235353333623366326635316138336461336339323730303936333762616566643335613536616464623762613939626362323731373431376262626266643464363864376434663033623433633465343462373563346465323432343164306161323531356666656464336264353136396364316438393964656561303065").unwrap();
        let (_, public) = key(1);
        assert!(verify_with(&[public.as_str()], &signed, false, "windows", "0.7.38").is_ok());
    }

    #[test]
    fn built_in_keys_are_two_distinct_ed25519_keys() {
        let keys: Vec<_> = PUBLISHER_KEYS.iter().map(|key| unhex(key.trim().as_bytes()).expect("hex")).collect();
        assert!(keys.iter().all(|key| key.len() == 32));
        assert_ne!(keys[0], keys[1]);
    }
}
