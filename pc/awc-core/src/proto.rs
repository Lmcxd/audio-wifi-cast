//! Protocolo v1 (ver docs/protocol-v1.md): firma de paquetes y calculos de emparejamiento.

use hmac::{Hmac, Mac};
use sha2::{Digest, Sha256};

type HmacSha256 = Hmac<Sha256>;

pub const MAGIC: u8 = 0xA7;
pub const VERSION: u8 = 1;
pub const HEADER_LEN: usize = 16;
pub const MAC_LEN: usize = 8;

/// H(k, a, b, ...) = HMAC-SHA256(k, a || 0x00 || b || 0x00 ...)
pub fn h(key: &[u8], parts: &[&[u8]]) -> [u8; 32] {
    let mut m = HmacSha256::new_from_slice(key).expect("HMAC acepta cualquier largo de clave");
    for (i, p) in parts.iter().enumerate() {
        if i > 0 {
            m.update(&[0u8]);
        }
        m.update(p);
    }
    m.finalize().into_bytes().into()
}

pub fn k0(code: &str) -> [u8; 32] {
    let mut s = Sha256::new();
    s.update(b"awc1|");
    s.update(code.as_bytes());
    s.finalize().into()
}

/// Prueba que manda la PC al emparejar: H(k0, "pair", pc_id, n1).
pub fn pair_proof(code: &str, pc_id: &str, n1: &[u8; 16]) -> [u8; 32] {
    h(&k0(code), &[b"pair", pc_id.as_bytes(), n1])
}

/// Clave de sesion: K = H(k0, "key", n1, n2).
pub fn derive_key(code: &str, n1: &[u8; 16], n2: &[u8; 16]) -> [u8; 32] {
    h(&k0(code), &[b"key", n1, n2])
}

/// Prueba del celular: H(K, "phone", n1, n2).
pub fn phone_proof(key: &[u8; 32], n1: &[u8; 16], n2: &[u8; 16]) -> [u8; 32] {
    h(key, &[b"phone", n1, n2])
}

/// Firma para olvidar: H(K, "unpair", pc_id).
pub fn unpair_mac(key: &[u8; 32], pc_id: &str) -> [u8; 32] {
    h(key, &[b"unpair", pc_id.as_bytes()])
}

/// Firma del desafio de direccion que manda la PC: H(K, "alive-req", pc_id, n, ip).
pub fn alive_request_mac(key: &[u8; 32], pc_id: &str, n: &[u8; 16], ip: &str) -> [u8; 32] {
    h(key, &[b"alive-req", pc_id.as_bytes(), n, ip.as_bytes()])
}

/// Respuesta del celular al desafio de direccion: H(K, "alive", n, ip).
pub fn alive_mac(key: &[u8; 32], n: &[u8; 16], ip: &str) -> [u8; 32] {
    h(key, &[b"alive", n, ip.as_bytes()])
}

/// Firma de 8 bytes de un paquete de audio: HMAC-SHA256(K, encabezado || PCM)[0..8].
pub fn sign_packet(key: &[u8; 32], header: &[u8], pcm: &[u8]) -> [u8; MAC_LEN] {
    let mut m = HmacSha256::new_from_slice(key).unwrap();
    m.update(header);
    m.update(pcm);
    let full = m.finalize().into_bytes();
    let mut out = [0u8; MAC_LEN];
    out.copy_from_slice(&full[..MAC_LEN]);
    out
}

/// Arma un paquete de audio v1 completo (encabezado + PCM int16 LE + firma) en `out`.
pub fn build_audio_packet(key: &[u8; 32], seq: u32, ts_us: u64, pcm: &[i16], out: &mut Vec<u8>) {
    out.clear();
    out.push(MAGIC);
    out.push(VERSION);
    out.extend_from_slice(&0u16.to_le_bytes());
    out.extend_from_slice(&seq.to_le_bytes());
    out.extend_from_slice(&ts_us.to_le_bytes());
    for v in pcm {
        out.extend_from_slice(&v.to_le_bytes());
    }
    let mac = sign_packet(key, &out[..HEADER_LEN], &out[HEADER_LEN..]);
    out.extend_from_slice(&mac);
}

pub fn random_bytes<const N: usize>() -> [u8; N] {
    let mut b = [0u8; N];
    getrandom::getrandom(&mut b).expect("sin fuente de azar del sistema");
    b
}

pub fn to_hex(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02x}")).collect()
}

pub fn from_hex(s: &str) -> Option<Vec<u8>> {
    // solo digitos hex ASCII: con texto multibyte el corte por bytes de abajo entraria en panico
    if s.len() % 2 != 0 || !s.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    (0..s.len() / 2)
        .map(|i| u8::from_str_radix(&s[2 * i..2 * i + 2], 16).ok())
        .collect()
}

pub fn from_hex_fixed<const N: usize>(s: &str) -> Option<[u8; N]> {
    let v = from_hex(s)?;
    v.try_into().ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn n1() -> [u8; 16] {
        from_hex_fixed("000102030405060708090a0b0c0d0e0f").unwrap()
    }
    fn n2() -> [u8; 16] {
        from_hex_fixed("101112131415161718191a1b1c1d1e1f").unwrap()
    }

    #[test]
    fn vectores_del_protocolo() {
        assert_eq!(
            to_hex(&k0("123456")),
            "52e9e67bd4115ea7b4030ef97195276603eeca136f839e507b76ed32a42d1283"
        );
        assert_eq!(
            to_hex(&pair_proof("123456", "pc-test", &n1())),
            "8ff7d83761d3933a1c36a91307627e4b7a249c5b8853710265a1b9f001858902"
        );
        let k = derive_key("123456", &n1(), &n2());
        assert_eq!(
            to_hex(&k),
            "a95d7a534df93be1b13b411bdd3d88735ffa9a510bab22918302cac6f02bbc73"
        );
        assert_eq!(
            to_hex(&phone_proof(&k, &n1(), &n2())),
            "87453cb5d6b4c449aba5544cc7568f0adb4faa9f930ab9b92bd902f3af21032f"
        );
        assert_eq!(
            to_hex(&unpair_mac(&k, "pc-test")),
            "18cc45c584bff3ae4a1e965a0d20c72b1f40980c1b89057de33c782feaf84c3c"
        );
    }

    #[test]
    fn vector_de_verificacion_de_direccion() {
        let k = derive_key("123456", &n1(), &n2());
        let n: [u8; 16] = from_hex_fixed("202122232425262728292a2b2c2d2e2f").unwrap();
        assert_eq!(
            to_hex(&alive_request_mac(&k, "pc-test", &n, "192.0.2.10")),
            "1957c6ed5d263fff35bc2448445e4c06fc33c326ff2a8f29d4b56981aea11869"
        );
        assert_eq!(
            to_hex(&alive_mac(&k, &n, "192.0.2.10")),
            "4bb54dc04e7d4368249ba0318ad2a0988035c1b77c8f4da7a08f9524369f3b3b"
        );
    }

    #[test]
    fn hex_invalido_no_entra_en_panico() {
        assert_eq!(from_hex("\u{e9}\u{e9}"), None);
        assert_eq!(from_hex("a\u{e9}b"), None);
        assert_eq!(from_hex("+f"), None);
        assert_eq!(from_hex("abc"), None);
        assert_eq!(from_hex("0aFF"), Some(vec![10, 255]));
    }

    #[test]
    fn paquete_de_audio_de_ejemplo() {
        let k = derive_key("123456", &n1(), &n2());
        let mut out = Vec::new();
        build_audio_packet(&k, 42, 1234567890123, &[1, -1, 2, -2], &mut out);
        assert_eq!(to_hex(&out[..16]), "a70100002a000000cb04fb711f010000");
        assert_eq!(to_hex(&out[16..24]), "0100ffff0200feff");
        assert_eq!(to_hex(&out[24..]), "ce6cadebe0561871");
    }
}
