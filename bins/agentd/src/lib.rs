//! agentd: the agent API front door. MCP-style JSON-RPC over stdio, one token per agent,
//! capability tiers, a path jail per agent sandbox, and a hash-chained audit log.
//! It opens no TCP port. The shared session talks to the sim over the sim's stdin/stdout.

pub mod audit;
pub mod config;
pub mod jail;
pub mod sandbox;
pub mod server;
pub mod session;

use sha2::{Digest, Sha256};

pub const API_VERSION: &str = "1";
pub const MCP_PROTOCOL_VERSION: &str = "2025-11-25";

pub fn sha256_hex(b: &[u8]) -> String {
    let d = Sha256::digest(b);
    d.iter().map(|x| format!("{x:02x}")).collect()
}

/// Constant-time comparison of two equal-length hex digests.
pub fn ct_eq(a: &str, b: &str) -> bool {
    let (a, b) = (a.as_bytes(), b.as_bytes());
    if a.len() != b.len() {
        return false;
    }
    a.iter().zip(b).fold(0u8, |acc, (x, y)| acc | (x ^ y)) == 0
}
