//! Tak på samtidige tilkoblinger, så én avsender ikke kan fylle opp serveren.
//!
//! Hver tilkobling (chat og filoverføring) holder en [`Permit`] så lenge den
//! lever. Antallet brukes også til å vente på at alle er ferdige ved avslutning.

use std::collections::HashMap;
use std::net::{IpAddr, Ipv6Addr};
use std::sync::{Arc, Mutex, MutexGuard};

/// Høyeste antall tilkoblinger i alt.
pub const MAX_CONNECTIONS: usize = 2000;
/// Høyeste antall fra samme adresse. En husstand deler ofte én adresse, og
/// hver filoverføring er en egen tilkobling.
pub const MAX_PER_ADDRESS: usize = 64;

#[derive(Default)]
struct Counts {
    total: usize,
    by_address: HashMap<IpAddr, usize>,
}

#[derive(Clone)]
pub(crate) struct Gate {
    counts: Arc<Mutex<Counts>>,
    max_total: usize,
    /// 0 betyr ingen grense per adresse.
    max_per_address: usize,
}

/// En plass. Frigjøres når den droppes.
pub(crate) struct Permit {
    counts: Arc<Mutex<Counts>>,
    key: Option<IpAddr>,
}

impl Default for Gate {
    fn default() -> Self {
        Self::new(MAX_CONNECTIONS, MAX_PER_ADDRESS)
    }
}

fn lock(counts: &Mutex<Counts>) -> MutexGuard<'_, Counts> {
    counts.lock().unwrap_or_else(|e| e.into_inner())
}

/// Adressen det telles på. Loopback telles ikke: en tunnelagent (playit) eller
/// en mellomtjener på samme maskin gir alle brukerne den adressen. For IPv6
/// telles hele /64-nettet, siden én maskin har uendelig mange adresser i det.
fn key(ip: IpAddr) -> Option<IpAddr> {
    let ip = ip.to_canonical();
    if ip.is_loopback() {
        return None;
    }
    Some(match ip {
        IpAddr::V4(_) => ip,
        IpAddr::V6(v6) => {
            let s = v6.segments();
            IpAddr::V6(Ipv6Addr::new(s[0], s[1], s[2], s[3], 0, 0, 0, 0))
        }
    })
}

impl Gate {
    pub(crate) fn new(max_total: usize, max_per_address: usize) -> Self {
        Self {
            counts: Arc::default(),
            max_total,
            max_per_address,
        }
    }

    pub(crate) fn enter(&self, ip: IpAddr) -> Option<Permit> {
        let key = key(ip).filter(|_| self.max_per_address > 0);
        let mut c = lock(&self.counts);
        if c.total >= self.max_total {
            return None;
        }
        if let Some(k) = key {
            let n = c.by_address.entry(k).or_default();
            if *n >= self.max_per_address {
                return None;
            }
            *n += 1;
        }
        c.total += 1;
        Some(Permit {
            counts: self.counts.clone(),
            key,
        })
    }

    pub(crate) fn open(&self) -> usize {
        lock(&self.counts).total
    }
}

impl Drop for Permit {
    fn drop(&mut self) {
        let mut c = lock(&self.counts);
        c.total -= 1;
        if let Some(k) = self.key
            && let Some(n) = c.by_address.get_mut(&k)
        {
            *n -= 1;
            if *n == 0 {
                c.by_address.remove(&k);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn limits_per_address_and_in_total() {
        let gate = Gate::new(5, 2);
        let ip = |s: &str| s.parse::<IpAddr>().unwrap();
        let a = gate.enter(ip("10.0.0.1")).unwrap();
        let _b = gate.enter(ip("::ffff:10.0.0.1")).unwrap();
        assert!(gate.enter(ip("10.0.0.1")).is_none(), "samme adresse");
        drop(a);
        let _c = gate.enter(ip("10.0.0.1")).unwrap();
        // Samme /64 regnes som samme adresse.
        let _d = gate.enter(ip("2001:db8::1")).unwrap();
        let _e = gate.enter(ip("2001:db8::2")).unwrap();
        assert!(gate.enter(ip("2001:db8::3")).is_none());
        // Loopback har bare totalgrensen.
        let _f = gate.enter(ip("127.0.0.1")).unwrap();
        assert!(gate.enter(ip("127.0.0.1")).is_none(), "fullt");
        assert_eq!(gate.open(), 5);
    }
}
