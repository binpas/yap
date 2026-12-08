//! Token bucket for outgoing lines (flood protection).

#[derive(Clone, Debug)]
pub struct Throttle {
    burst: u32,
    interval_ms: u64,
    tokens: u32,
    /// When the next token comes back; only meaningful while `tokens < burst`.
    refill_at: u64,
}

impl Throttle {
    /// `burst` lines at once, then one line per `interval_ms`.
    pub fn new(burst: u32, interval_ms: u64) -> Throttle {
        Throttle { burst, interval_ms, tokens: burst, refill_at: 0 }
    }

    /// Takes one token; false when the bucket is empty.
    pub fn take(&mut self, now_ms: u64) -> bool {
        while self.tokens < self.burst && now_ms >= self.refill_at {
            self.tokens += 1;
            self.refill_at += self.interval_ms;
        }
        if self.tokens == 0 {
            return false;
        }
        if self.tokens == self.burst {
            self.refill_at = now_ms + self.interval_ms;
        }
        self.tokens -= 1;
        true
    }

    /// The earliest `now_ms` at which `take` succeeds (0 when a token is available).
    pub fn next_ready_ms(&self) -> u64 {
        if self.tokens > 0 { 0 } else { self.refill_at }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bucket() {
        let mut t = Throttle::new(4, 2000);
        for _ in 0..4 {
            assert!(t.take(0));
        }
        assert!(!t.take(0));
        assert_eq!(t.next_ready_ms(), 2000);
        assert!(!t.take(1999));
        assert!(t.take(2000));
        assert!(!t.take(2000));
        assert!(t.take(4000));
    }
}
