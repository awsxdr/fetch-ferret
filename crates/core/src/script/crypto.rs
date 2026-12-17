//! Hashing and encoding for scripts that sign requests.

use base64::{Engine, engine::general_purpose};
use hmac::{Hmac, KeyInit, Mac};
use sha1::Sha1;
use sha2::{Digest, Sha256, Sha512};

fn encode(bytes: &[u8], encoding: &str) -> Result<String, String> {
    match encoding {
        "hex" => Ok(bytes.iter().map(|b| format!("{b:02x}")).collect()),
        "base64" => Ok(general_purpose::STANDARD.encode(bytes)),
        "base64url" => Ok(general_purpose::URL_SAFE_NO_PAD.encode(bytes)),
        other => Err(format!(
            "unknown encoding `{other}`. Use hex, base64 or base64url"
        )),
    }
}

fn unknown(algorithm: &str) -> String {
    format!("unknown algorithm `{algorithm}`. Use md5, sha1, sha256 or sha512")
}

pub fn hash(algorithm: &str, data: &str, encoding: &str) -> Result<String, String> {
    let data = data.as_bytes();
    let bytes = match algorithm.to_ascii_lowercase().as_str() {
        "md5" => md5::Md5::digest(data).to_vec(),
        "sha1" => Sha1::digest(data).to_vec(),
        "sha256" => Sha256::digest(data).to_vec(),
        "sha512" => Sha512::digest(data).to_vec(),
        _ => return Err(unknown(algorithm)),
    };
    encode(&bytes, encoding)
}

fn mac<M: Mac + KeyInit>(key: &str, data: &str) -> Vec<u8> {
    // HMAC accepts keys of any length.
    let mut mac = <M as KeyInit>::new_from_slice(key.as_bytes()).expect("any key length works");
    mac.update(data.as_bytes());
    mac.finalize().into_bytes().to_vec()
}

pub fn hmac(algorithm: &str, key: &str, data: &str, encoding: &str) -> Result<String, String> {
    let bytes = match algorithm.to_ascii_lowercase().as_str() {
        "md5" => mac::<Hmac<md5::Md5>>(key, data),
        "sha1" => mac::<Hmac<Sha1>>(key, data),
        "sha256" => mac::<Hmac<Sha256>>(key, data),
        "sha512" => mac::<Hmac<Sha512>>(key, data),
        _ => return Err(unknown(algorithm)),
    };
    encode(&bytes, encoding)
}

pub fn base64_encode(text: &str) -> String {
    general_purpose::STANDARD.encode(text.as_bytes())
}

pub fn base64_decode(text: &str) -> Result<String, String> {
    // Be lenient about padding and the URL-safe alphabet: both turn up in tokens.
    let cleaned: String = text
        .trim_end_matches('=')
        .chars()
        .map(|c| match c {
            '-' => '+',
            '_' => '/',
            c => c,
        })
        .collect();
    let bytes = general_purpose::STANDARD_NO_PAD
        .decode(cleaned)
        .map_err(|_| "that isn't valid base64".to_string())?;
    String::from_utf8(bytes).map_err(|_| "the decoded bytes aren't valid UTF-8 text".to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hashes_match_known_vectors() {
        assert_eq!(
            hash("sha256", "abc", "hex").unwrap(),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
        assert_eq!(
            hash("sha1", "abc", "hex").unwrap(),
            "a9993e364706816aba3e25717850c26c9cd0d89d"
        );
        assert_eq!(
            hash("md5", "abc", "hex").unwrap(),
            "900150983cd24fb0d6963f7d28e17f72"
        );
        assert_eq!(hash("SHA512", "abc", "hex").unwrap().len(), 128);
    }

    #[test]
    fn hmac_matches_rfc_4231_test_case_2() {
        assert_eq!(
            hmac("sha256", "Jefe", "what do ya want for nothing?", "hex").unwrap(),
            "5bdcc146bf60754e6a042426089575c75a003f089d2739839dec58b964ec3843"
        );
    }

    #[test]
    fn output_can_be_base64() {
        assert_eq!(
            hash("sha1", "abc", "base64").unwrap(),
            "qZk+NkcGgWq6PiVxeFDCbJzQ2J0="
        );
        assert!(!hash("sha1", "abc", "base64url").unwrap().contains('='));
    }

    #[test]
    fn unknown_names_are_explained() {
        assert!(hash("rot13", "a", "hex").unwrap_err().contains("rot13"));
        assert!(hash("sha1", "a", "octal").unwrap_err().contains("octal"));
    }

    #[test]
    fn base64_round_trips_text() {
        let text = "héllo wörld ✓";
        assert_eq!(base64_decode(&base64_encode(text)).unwrap(), text);
    }

    #[test]
    fn base64_decoding_forgives_padding_and_the_url_alphabet() {
        assert_eq!(base64_decode("aGk").unwrap(), "hi");
        assert_eq!(base64_decode("PDw_Pz4-").unwrap(), "<<??>>");
        assert!(base64_decode("***").is_err());
    }
}
