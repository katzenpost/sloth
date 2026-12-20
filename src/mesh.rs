// Lifted from hushphone (https://github.com/katzenpost/hushphone, src/mesh.rs), AGPL-3.0-only.
//! Reaching a Pigeonhole replica on a Reticulum mesh.

/// namenlos's bridge replica, shared by the mesh and the mixnet.
pub const BRIDGE: &str = "162.220.11.225:4242";
/// namenlos's box plaintext size.
pub const BOX_SIZE: usize = 1549;

/// `replica`'s host, without brackets, and port; an error naming `--replica` if it is not
/// `host:port`.
pub fn host_port(replica: &str) -> Result<(&str, &str), String> {
    let bad = || format!("--replica wants HOST:PORT, got {replica:?}");
    let (host, port) = replica
        .rsplit_once(':')
        .filter(|(h, p)| !h.is_empty() && !p.is_empty() && p.bytes().all(|b| b.is_ascii_digit()))
        .ok_or_else(bad)?;
    let host = host.trim_start_matches('[').trim_end_matches(']');
    if host.chars().any(|c| c.is_whitespace() || c == '[' || c == ']') {
        return Err(bad());
    }
    Ok((host, port))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn replicas_are_host_and_port() {
        assert_eq!(host_port(BRIDGE), Ok(("162.220.11.225", "4242")));
        assert_eq!(host_port("[::1]:4242"), Ok(("::1", "4242")));
        for bad in ["nohost", ":4242", "h:", "h:42x", "a b:1"] {
            assert!(host_port(bad).is_err(), "{bad}");
        }
    }
}
