//! Local pairing admission. Each endpoint verifies its peer independently.

use ring::digest::{digest, SHA256};
use rustls::pki_types::CertificateDer;
use std::sync::Arc;
use std::time::{Duration, Instant};

/// Apply this limit before reading a certificate from a stream as well.
pub const MAX_CERTIFICATE_BYTES: usize = 16 * 1024;
pub const PAIRING_WINDOW: Duration = Duration::from_secs(60);

/// Display this full certificate fingerprint on the device that owns the key.
pub fn fingerprint(cert: &CertificateDer<'_>) -> [u8; 32] {
    digest(&SHA256, cert.as_ref()).as_ref().try_into().unwrap()
}

/// Local approval prompt, bound to exactly one offer on one endpoint.
#[derive(Debug)]
pub struct Prompt {
    attempt: Arc<()>,
    pub fingerprint: [u8; 32],
}

#[derive(Default)]
pub struct Pairing {
    deadline: Option<Instant>,
    pending: Option<(Arc<()>, CertificateDer<'static>)>,
}

impl Pairing {
    /// Open a fresh window in response to a local user action.
    pub fn open(&mut self, now: Instant) {
        self.cancel();
        self.deadline = now.checked_add(PAIRING_WINDOW);
    }

    /// Close the entire local pairing window and discard its pending request.
    pub fn cancel(&mut self) {
        self.deadline = None;
        self.pending = None;
    }

    fn is_open(&mut self, now: Instant) -> bool {
        if self.deadline.is_some_and(|end| now < end) {
            return true;
        }
        self.cancel();
        false
    }

    /// Accept one candidate per locally opened window. Supply the local monotonic time.
    pub fn offer(&mut self, cert: CertificateDer<'static>, now: Instant) -> Option<Prompt> {
        if !self.is_open(now) || self.pending.is_some() {
            return None;
        }
        if cert.is_empty() || cert.len() > MAX_CERTIFICATE_BYTES {
            self.cancel();
            return None;
        }
        let attempt = Arc::new(());
        let prompt = Prompt {
            attempt: Arc::clone(&attempt),
            fingerprint: fingerprint(&cert),
        };
        // An incoming Vec can have excess capacity even when its length is small.
        self.pending = Some((attempt, cert.as_ref().to_vec().into()));
        Some(prompt)
    }

    fn take_candidate(&mut self, prompt: &Prompt, now: Instant) -> Option<CertificateDer<'static>> {
        if !self.is_open(now) || !Arc::ptr_eq(&self.pending.as_ref()?.0, &prompt.attempt) {
            return None;
        }
        let (_, cert) = self.pending.take()?;
        self.cancel();
        Some(cert)
    }

    /// Deny the request associated with this prompt while it is still active.
    pub fn deny(&mut self, prompt: &Prompt, now: Instant) -> bool {
        self.take_candidate(prompt, now).is_some()
    }

    /// Supply the full fingerprint obtained independently from the other device.
    /// Use the returned exact DER pin in mutual TLS. Persist trust only after
    /// the handshake proves possession of both private keys. A replacement
    /// certificate requires fresh pairing, even if the public key is reused.
    pub fn approve(
        &mut self,
        prompt: &Prompt,
        verified: &[u8; 32],
        now: Instant,
    ) -> Option<CertificateDer<'static>> {
        let cert = self.take_candidate(prompt, now)?;
        (fingerprint(&cert) == *verified).then_some(cert)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cert(bytes: &'static [u8]) -> CertificateDer<'static> {
        CertificateDer::from(bytes)
    }

    #[test]
    fn approval_requires_local_window_and_returns_exact_der_once() {
        let now = Instant::now();
        let mut state = Pairing::default();
        assert!(state.offer(cert(b"abc"), now).is_none());
        state.open(now);
        let prompt = state.offer(cert(b"abc"), now).unwrap();
        assert!(state.offer(cert(b"other"), now).is_none());
        // SHA-256("abc"), independently known.
        let expected = [
            0xba, 0x78, 0x16, 0xbf, 0x8f, 0x01, 0xcf, 0xea, 0x41, 0x41, 0x40, 0xde, 0x5d, 0xae,
            0x22, 0x23, 0xb0, 0x03, 0x61, 0xa3, 0x96, 0x17, 0x7a, 0x9c, 0xb4, 0x10, 0xff, 0x61,
            0xf2, 0x00, 0x15, 0xad,
        ];
        assert_eq!(prompt.fingerprint, expected);
        assert_eq!(state.approve(&prompt, &expected, now), Some(cert(b"abc")));
        assert!(state.approve(&prompt, &expected, now).is_none());
    }

    #[test]
    fn denial_expiry_and_replacement_invalidate_old_prompts() {
        let now = Instant::now();
        let mut state = Pairing::default();
        state.open(now);
        let old = state.offer(cert(b"a"), now).unwrap();
        state.cancel();
        assert!(state.approve(&old, &old.fingerprint, now).is_none());
        state.open(now);
        let current = state.offer(cert(b"a"), now).unwrap();
        assert!(state.approve(&old, &old.fingerprint, now).is_none());
        assert!(state.approve(&current, &[0; 32], now).is_none());
        assert!(state.approve(&current, &current.fingerprint, now).is_none());
        state.open(now);
        let late = state.offer(cert(b"a"), now + PAIRING_WINDOW / 2).unwrap();
        assert!(state
            .approve(&late, &late.fingerprint, now + PAIRING_WINDOW)
            .is_none());
        state.open(now);
        assert!(state.offer(cert(b"a"), now + PAIRING_WINDOW).is_none());
    }

    #[test]
    fn deny_applies_only_to_the_current_unexpired_prompt() {
        let now = Instant::now();
        let mut state = Pairing::default();
        state.open(now);
        let old = state.offer(cert(b"a"), now).unwrap();
        state.open(now);
        let current = state.offer(cert(b"a"), now).unwrap();
        assert!(!state.deny(&old, now));
        assert!(state.deny(&current, now));
        assert!(state.approve(&current, &current.fingerprint, now).is_none());
        assert!(state.offer(cert(b"a"), now).is_none());
        state.open(now);
        let expired = state.offer(cert(b"a"), now).unwrap();
        assert!(!state.deny(&expired, now + PAIRING_WINDOW));
    }

    #[test]
    fn malformed_sizes_close_the_window() {
        let now = Instant::now();
        let mut state = Pairing::default();
        for bytes in [vec![], vec![0; MAX_CERTIFICATE_BYTES + 1]] {
            state.open(now);
            assert!(state.offer(bytes.into(), now).is_none());
            assert!(state.offer(cert(b"valid size"), now).is_none());
        }
    }
}
