//! Tickets for the tunnel. Each one opens it once, and only for a short time.

use std::collections::VecDeque;
use std::sync::{Mutex, MutexGuard, PoisonError};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use base64::Engine;
use base64::prelude::BASE64_URL_SAFE_NO_PAD;

const LIFETIME: Duration = Duration::from_secs(30);
/// How many can wait. A new one takes the place of the oldest.
const MOST: usize = 1024;

/// A ticket for the client.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Issued {
    pub ticket: String,
    /// In milliseconds since 1970.
    pub ends: i64,
}

struct Ticket<T> {
    text: String,
    ends: Duration,
    holder: T,
}

/// The tickets that nobody has shown yet. `T` says who asked for one.
pub struct Tickets<T>(Mutex<VecDeque<Ticket<T>>>);

impl<T> Default for Tickets<T> {
    fn default() -> Self {
        Self(Mutex::default())
    }
}

impl<T> Tickets<T> {
    fn lock(&self) -> MutexGuard<'_, VecDeque<Ticket<T>>> {
        // Every change is a single step, so what is inside is whole after a panic.
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub fn issue(&self, holder: T) -> Issued {
        let mut secret = [0; 32];
        rand::fill(&mut secret);
        self.issue_at(BASE64_URL_SAFE_NO_PAD.encode(secret), holder, now())
    }

    fn issue_at(&self, text: String, holder: T, now: Duration) -> Issued {
        let mut all = self.lock();
        all.retain(|ticket| ticket.ends > now);
        while all.len() >= MOST {
            all.pop_front();
        }
        let ends = now + LIFETIME;
        let issued = Issued {
            ticket: text.clone(),
            ends: i64::try_from(ends.as_millis()).unwrap_or(i64::MAX),
        };
        all.push_back(Ticket { text, ends, holder });
        issued
    }

    /// Takes a ticket and says who asked for it. It is gone afterwards in any case.
    pub fn redeem(&self, text: &str) -> Option<T> {
        self.redeem_at(text, now())
    }

    fn redeem_at(&self, text: &str, now: Duration) -> Option<T> {
        let mut all = self.lock();
        let at = all.iter().position(|ticket| ticket.text == text)?;
        let ticket = all.remove(at)?;
        (ticket.ends > now).then_some(ticket.holder)
    }
}

fn now() -> Duration {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    const SECOND: Duration = Duration::from_secs(1);

    #[test]
    fn a_ticket_works_once_and_for_a_short_time() {
        let tickets = Tickets::default();
        let issued = tickets.issue_at("a".into(), 7, SECOND);
        assert_eq!((&*issued.ticket, issued.ends), ("a", 31_000));
        assert_eq!(tickets.redeem_at("b", SECOND), None);
        assert_eq!(tickets.redeem_at("a", SECOND * 30), Some(7));
        assert_eq!(tickets.redeem_at("a", SECOND * 30), None);

        tickets.issue_at("late".into(), 7, SECOND);
        assert_eq!(tickets.redeem_at("late", SECOND * 31), None);
        assert_eq!(tickets.redeem_at("late", SECOND), None, "it is gone");
    }

    #[test]
    fn a_new_ticket_takes_the_place_of_the_oldest() {
        let tickets = Tickets::default();
        for number in 0..=MOST {
            tickets.issue_at(number.to_string(), number, SECOND);
        }
        assert_eq!(tickets.redeem_at("0", SECOND), None);
        assert_eq!(tickets.redeem_at("1", SECOND), Some(1));
        tickets.issue_at("new".into(), 0, SECOND * 40);
        assert_eq!(tickets.lock().len(), 1, "the others were too old");
    }

    #[test]
    fn nobody_can_guess_a_ticket() {
        let tickets = Tickets::default();
        let (one, other) = (tickets.issue(()).ticket, tickets.issue(()).ticket);
        assert_eq!((one.len(), other.len()), (43, 43));
        assert_ne!(one, other);
    }
}
