use sha2::{Digest, Sha256};

pub fn visitor_id(salt: impl AsRef<[u8]>, site_id: &str, ip: &str, user_agent: impl AsRef<[u8]>) -> String {
    let mut hash = Sha256::new();
    hash.update(salt);
    for field in [site_id.as_bytes(), ip.as_bytes(), user_agent.as_ref()] {
        hash.update(b"|");
        hash.update(field);
    }
    // The event store uses the leading 60 bits in network byte order.
    let mut prefix = [0; 8];
    prefix.copy_from_slice(&hash.finalize()[..8]);
    (u64::from_be_bytes(prefix) >> 4).to_string()
}
