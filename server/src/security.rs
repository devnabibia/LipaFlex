//! Hashing, random tokens and input validation.

use pbkdf2::pbkdf2_hmac;
use rand::{rngs::OsRng, RngCore};
use sha2::{Digest, Sha256};
use subtle::ConstantTimeEq;

const PBKDF2_ITER: u32 = 600_000;

pub fn hash(secret: &str) -> String {
    hex::encode(Sha256::digest(secret.as_bytes()))
}

pub fn random_hex(bytes: usize) -> String {
    let mut b = vec![0; bytes];
    OsRng.fill_bytes(&mut b); // panics if the OS has no randomness
    hex::encode(b)
}

pub fn same(a: &str, b: &str) -> bool {
    a.as_bytes().ct_eq(b.as_bytes()).into()
}

fn derive(password: &str, salt: &str, iter: u32) -> [u8; 32] {
    let mut out = [0; 32];
    pbkdf2_hmac::<Sha256>(password.as_bytes(), salt.as_bytes(), iter, &mut out);
    out
}

/// Format `iterations$salt$hex`, the same as the previous Go service.
fn hash_password_blocking(password: &str) -> String {
    let salt = random_hex(16);
    let key = hex::encode(derive(password, &salt, PBKDF2_ITER));
    format!("{PBKDF2_ITER}${salt}${key}")
}

fn check_password_blocking(stored: &str, password: &str) -> bool {
    let parts: Vec<&str> = stored.split('$').collect();
    let [iter, salt, want] = parts[..] else { return false };
    let (Ok(iter), Ok(want)) = (iter.parse::<u32>(), hex::decode(want)) else { return false };
    iter > 0 && bool::from(derive(password, salt, iter).ct_eq(&want))
}

// PBKDF2 takes a while, so keep it off the async worker threads.
pub async fn hash_password(password: String) -> String {
    tokio::task::spawn_blocking(move || hash_password_blocking(&password))
        .await
        .expect("hashing task")
}

pub async fn check_password(stored: String, password: String) -> bool {
    tokio::task::spawn_blocking(move || check_password_blocking(&stored, &password))
        .await
        .unwrap_or(false)
}

pub fn valid_email(s: &str) -> bool {
    let Some((local, domain)) = s.split_once('@') else { return false };
    let atom = |part: &str| {
        part.split('.').all(|p| {
            !p.is_empty()
                && p.chars()
                    .all(|c| !c.is_ascii() || c.is_ascii_alphanumeric() || "!#$%&'*+-/=?^_`{|}~".contains(c))
        })
    };
    s.len() <= 254 && !s.chars().any(|c| c.is_whitespace() || c.is_control()) && atom(local) && atom(domain)
}

pub fn valid_password(s: &str) -> bool {
    (10..=128).contains(&s.len())
}

/// Kenyan number in international form: 254 followed by nine digits.
pub fn valid_phone(s: &str) -> bool {
    s.len() == 12 && s.starts_with("254") && s.bytes().all(|b| b.is_ascii_digit())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pbkdf2_known_vector() {
        assert_eq!(
            hex::encode(derive("password", "salt", 4096)),
            "c5e478d59288c841aa530db6845c4c8d962893a001ce4e11a4963873aa98134a"
        );
    }

    #[test]
    fn password_round_trip() {
        let h = hash_password_blocking("correct horse battery");
        assert!(check_password_blocking(&h, "correct horse battery"));
        assert!(!check_password_blocking(&h, "wrong password!"));
        assert!(!check_password_blocking("", ""));
    }

    #[test]
    fn validation() {
        assert!(valid_phone("254712345678"));
        for bad in ["0712345678", "+254712345678", "25471234567", "2547123456789", ""] {
            assert!(!valid_phone(bad), "{bad}");
        }
        assert!(valid_email("a.b+c@shop.co.ke"));
        for bad in ["a", "a@", "@b", "a b@c.d", "A <a@b.c>", "a@@b"] {
            assert!(!valid_email(bad), "{bad}");
        }
    }
}
