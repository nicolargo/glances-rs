//! Bearer tokens minted by `POST /api/5/token` (ARCHITECTURE.md §7.2).
//!
//! The Glances v5 client trades its password for a token once per
//! connection, then sends `Authorization: Bearer <token>`. Glances mints a
//! JWT; the client never decodes it, it only needs a non-empty string. So
//! glances-rs mints **opaque** tokens instead: 32 bytes from the OS CSPRNG,
//! hex-encoded, kept in a small in-memory table with their expiry. No JWT
//! library, no signing key to configure, no `alg: none` pitfall. Like
//! Glances' default random per-process key, every token is invalid after a
//! restart (the client simply asks for a new one).
//!
//! The table is bounded ([`MAX_TOKENS`]): expired tokens are dropped on
//! every issue, and when it is still full the token closest to expiry is
//! evicted, so a client looping on `/token` cannot grow memory.

use constant_time_eq::constant_time_eq;
use std::sync::Mutex;
use std::time::{Duration, Instant};

/// Upper bound on live tokens. A Glances client holds one per connection;
/// 64 covers many clients for a few hundred bytes × 64 at most.
pub const MAX_TOKENS: usize = 64;

/// Random bytes per token (hex-encoded to twice that length).
const TOKEN_BYTES: usize = 32;

pub struct Tokens {
    ttl: Duration,
    live: Mutex<Vec<(String, Instant)>>,
}

impl Tokens {
    pub fn new(ttl: Duration) -> Self {
        Self {
            ttl,
            live: Mutex::new(Vec::new()),
        }
    }

    /// Token lifetime in whole seconds (the `expires_in` of the response).
    pub fn ttl_secs(&self) -> u64 {
        self.ttl.as_secs()
    }

    /// Mint a new token. `None` only if the OS random source fails, which
    /// the caller reports as a server error rather than minting a weak one.
    pub fn issue(&self) -> Option<String> {
        let mut bytes = [0u8; TOKEN_BYTES];
        getrandom::fill(&mut bytes).ok()?;
        let token: String = bytes.iter().map(|b| format!("{b:02x}")).collect();
        let now = Instant::now();
        let mut live = self.live.lock().unwrap_or_else(|e| e.into_inner());
        live.retain(|(_, expiry)| *expiry > now);
        if live.len() >= MAX_TOKENS
            && let Some(oldest) = live
                .iter()
                .enumerate()
                .min_by_key(|(_, (_, expiry))| *expiry)
                .map(|(i, _)| i)
        {
            live.swap_remove(oldest);
        }
        live.push((token.clone(), now + self.ttl));
        Some(token)
    }

    /// Is `token` a live, unexpired token? Every entry is compared with
    /// `constant_time_eq` and the scan never stops early, so the timing
    /// says nothing about which or how many bytes matched (§7.2).
    pub fn verify(&self, token: &str) -> bool {
        let now = Instant::now();
        let live = self.live.lock().unwrap_or_else(|e| e.into_inner());
        let mut ok = false;
        for (candidate, expiry) in live.iter() {
            ok |= constant_time_eq(candidate.as_bytes(), token.as_bytes()) && *expiry > now;
        }
        ok
    }

    #[cfg(test)]
    fn len(&self) -> usize {
        self.live.lock().unwrap().len()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn issued_tokens_verify_and_others_do_not() {
        let tokens = Tokens::new(Duration::from_secs(60));
        let a = tokens.issue().unwrap();
        let b = tokens.issue().unwrap();
        assert_eq!(a.len(), TOKEN_BYTES * 2);
        assert_ne!(a, b);
        assert!(tokens.verify(&a));
        assert!(tokens.verify(&b));
        assert!(!tokens.verify("not-a-token"));
        assert!(!tokens.verify(""));
    }

    #[test]
    fn expired_tokens_are_refused_and_pruned() {
        let tokens = Tokens::new(Duration::ZERO);
        let t = tokens.issue().unwrap();
        assert!(!tokens.verify(&t));
        tokens.issue().unwrap();
        // The first (expired) token was pruned on the second issue.
        assert_eq!(tokens.len(), 1);
    }

    #[test]
    fn the_table_is_bounded() {
        let tokens = Tokens::new(Duration::from_secs(60));
        let first = tokens.issue().unwrap();
        for _ in 0..MAX_TOKENS {
            tokens.issue().unwrap();
        }
        assert_eq!(tokens.len(), MAX_TOKENS);
        // The oldest token was evicted to make room.
        assert!(!tokens.verify(&first));
    }
}
