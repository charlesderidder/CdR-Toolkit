use std::time::{SystemTime, UNIX_EPOCH};

use anyhow::{Context, Result};
use argon2::Argon2;
use argon2::password_hash::{PasswordHash, PasswordHasher, PasswordVerifier, SaltString};
use data_encoding::BASE32_NOPAD;
use eframe::egui::{Color32, ColorImage};
use hmac::{Hmac, Mac};
use qrcode::{Color, QrCode};
use rand::Rng;
use rand_core::OsRng;
use sha1::Sha1;
use subtle::ConstantTimeEq;

type HmacSha1 = Hmac<Sha1>;

pub fn hash_password(password: &str) -> Result<String> {
    let salt = SaltString::generate(&mut OsRng);
    Ok(Argon2::default()
        .hash_password(password.as_bytes(), &salt)
        .map_err(|error| anyhow::anyhow!("wachtwoord hashen mislukt: {error}"))?
        .to_string())
}

pub fn verify_password(password_hash: &str, password: &str) -> bool {
    let Ok(parsed) = PasswordHash::new(password_hash) else {
        return false;
    };
    Argon2::default()
        .verify_password(password.as_bytes(), &parsed)
        .is_ok()
}

pub fn generate_totp_secret() -> String {
    let mut secret = [0_u8; 20];
    rand::rng().fill(&mut secret);
    BASE32_NOPAD.encode(&secret)
}

pub fn provisioning_uri(username: &str, secret: &str) -> String {
    let issuer = urlencoding::encode("CdR Toolkit");
    let account = urlencoding::encode(username);
    format!(
        "otpauth://totp/{issuer}:{account}?secret={secret}&issuer={issuer}&algorithm=SHA1&digits=6&period=30"
    )
}

pub fn verify_totp(secret: &str, token: &str) -> Option<u64> {
    if token.len() != 6 || !token.bytes().all(|byte| byte.is_ascii_digit()) {
        return None;
    }
    let secret = BASE32_NOPAD.decode(secret.as_bytes()).ok()?;
    if secret.len() < 16 {
        return None;
    }
    let now = SystemTime::now().duration_since(UNIX_EPOCH).ok()?.as_secs();
    let current_step = now / 30;
    let mut matched = None;
    for step in [
        current_step.saturating_sub(1),
        current_step,
        current_step + 1,
    ] {
        let expected = totp_code(&secret, step)?;
        if expected.as_bytes().ct_eq(token.as_bytes()).unwrap_u8() == 1 {
            matched = Some(step);
        }
    }
    matched
}

pub fn qr_image(value: &str) -> Result<ColorImage> {
    let code = QrCode::new(value.as_bytes()).context("QR-code maken mislukt")?;
    let width = code.width();
    let side = width + 8;
    let mut pixels = vec![Color32::WHITE; side * side];
    for (index, color) in code.to_colors().into_iter().enumerate() {
        if color == Color::Dark {
            let x = index % width + 4;
            let y = index / width + 4;
            pixels[y * side + x] = Color32::BLACK;
        }
    }
    Ok(ColorImage::new([side, side], pixels))
}

fn totp_code(secret: &[u8], step: u64) -> Option<String> {
    let mut mac = HmacSha1::new_from_slice(secret).ok()?;
    mac.update(&step.to_be_bytes());
    let digest = mac.finalize().into_bytes();
    let offset = (digest[19] & 0x0f) as usize;
    let value = (u32::from(digest[offset] & 0x7f) << 24)
        | (u32::from(digest[offset + 1]) << 16)
        | (u32::from(digest[offset + 2]) << 8)
        | u32::from(digest[offset + 3]);
    Some(format!("{:06}", value % 1_000_000))
}

#[cfg(test)]
mod tests {
    use std::time::{SystemTime, UNIX_EPOCH};

    use super::{BASE32_NOPAD, Color32, qr_image, totp_code, verify_password, verify_totp};

    #[test]
    fn password_hash_verifies_only_the_original_password() {
        let hash = crate::remote_auth::hash_password("correct horse battery staple").unwrap();
        assert!(verify_password(&hash, "correct horse battery staple"));
        assert!(!verify_password(&hash, "wrong password"));
    }

    #[test]
    fn totp_matches_the_rfc_sha1_vector() {
        let secret = b"12345678901234567890";
        let encoded = BASE32_NOPAD.encode(secret);
        let decoded = BASE32_NOPAD.decode(encoded.as_bytes()).unwrap();
        assert_eq!(
            totp_code(&decoded, 1_111_111_109 / 30).as_deref(),
            Some("081804")
        );
    }

    #[test]
    fn verifies_current_totp_and_rejects_malformed_codes() {
        let secret = b"12345678901234567890";
        let encoded = BASE32_NOPAD.encode(secret);
        let step = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_secs()
            / 30;
        let code = totp_code(secret, step).unwrap();

        assert_eq!(verify_totp(&encoded, &code), Some(step));
        assert_eq!(verify_totp(&encoded, "12345"), None);
        assert_eq!(verify_totp(&encoded, "abcdef"), None);
    }

    #[test]
    fn creates_a_square_qr_image_for_authenticator_pairing() {
        let image = qr_image("otpauth://totp/CdR%20Toolkit:test?secret=ABC").unwrap();
        assert_eq!(image.size[0], image.size[1]);
        assert!(image.size[0] > 20);
        assert_eq!(image.pixels[0], Color32::WHITE);
    }
}
