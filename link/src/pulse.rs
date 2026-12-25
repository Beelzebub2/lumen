//! When one side of a link asks the other whether it is still there.
//!
//! A phone in a pocket sleeps, and every packet from the PC wakes it. So two sides that both can `features::CALM` don't
//! ask by the clock what nobody needs to know: whoever sends something asks along with it and knows within seconds
//! whether it arrived, and a side that shows the link asks when someone looks. Only a link that has been silent for
//! very long is asked about for its own sake. With a side that can't, both ask every 25 seconds, as it expects. A link
//! through a server always asks by the clock, or the server would drop it.
//!
//! This only keeps time. The two apps send the pings and end the link.

use std::time::{Duration, Instant};

use crate::{PING_AFTER, PONG_TIMEOUT, SILENT_FOR};

/// At most this often is a ping sent along with other messages: someone who moves the PC's pointer from the phone sends
/// a hundred of those a second.
const PROOF_EVERY: Duration = Duration::from_secs(2);
/// Whoever was heard this recently is there.
const FRESH: Duration = Duration::from_secs(10);

/// What to do now.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Beat {
    /// Send a ping, then call `asked`.
    Ask,
    /// The other side did not answer.
    Unanswered,
    /// Nothing came from it for too long.
    Silent,
}

#[derive(Debug)]
pub struct Pulse {
    heard: Instant,
    sent: Instant,
    /// How long a calm link may be silent; `None` for one that asks by the clock.
    calm: Option<Duration>,
    /// By the clock: how long after it last sent something a side asks, and how long it goes on without hearing anything.
    every: Duration,
    silent: Duration,
    /// When the last ping went out, how many did, and how many were answered.
    asked: Option<Instant>,
    pings: u64,
    pongs: u64,
    /// By when the other side has to say something.
    answer_by: Option<Instant>,
    /// When to ask whether what was sent arrived.
    prove_at: Option<Instant>,
}

impl Pulse {
    pub fn new(now: Instant) -> Pulse {
        Pulse { heard: now, sent: now, calm: None, every: PING_AFTER, silent: SILENT_FOR, asked: None, pings: 0, pongs: 0, answer_by: None, prove_at: None }
    }

    /// Both sides can be calm: from now on asks only after `silence`, or when something was sent.
    pub fn calm(&mut self, silence: Duration) {
        self.calm = Some(silence);
    }

    /// The other side can't be calm, or not any more.
    pub fn steady(&mut self) {
        self.calm = None;
        self.prove_at = None;
    }

    /// The times of a link that isn't calm, where they are not the usual ones: through a server, which forgets a connection
    /// that is silent for long.
    pub fn by_clock(&mut self, every: Duration, silent: Duration) {
        self.every = every;
        self.silent = silent;
    }

    /// How long a ping may go unanswered, unless there is a reason to hurry.
    pub fn answer_within(&self) -> Duration {
        if self.is_calm() { PROOF_WITHIN } else { ANSWER_WITHIN }
    }

    pub fn is_calm(&self) -> bool {
        self.calm.is_some()
    }

    /// Something came from the other side.
    pub fn heard(&mut self, now: Instant) {
        self.heard = now;
        self.answer_by = None;
    }

    /// What came was a pong. They come in the order of the pings.
    pub fn answered(&mut self) {
        self.pongs += 1;
    }

    /// Something was sent. What `matters` is asked about; a pong or 20 ms of sound isn't.
    pub fn sent(&mut self, now: Instant, matters: bool) {
        self.sent = now;
        if matters && self.calm.is_some() && self.prove_at.is_none() {
            self.prove_at = Some(self.asked.map_or(now, |asked| now.max(asked + PROOF_EVERY)));
        }
    }

    /// A ping was sent, and the answer has to come `within` this time.
    pub fn asked(&mut self, now: Instant, within: Duration) {
        self.sent = now;
        self.asked = Some(now);
        self.pings += 1;
        self.prove_at = None;
        let by = now + within;
        self.answer_by = Some(self.answer_by.map_or(by, |earlier| earlier.min(by)));
    }

    /// Whether the other side was there a moment ago, so that asking tells nothing new.
    pub fn is_fresh(&self, now: Instant) -> bool {
        now.saturating_duration_since(self.heard) < FRESH
    }

    /// What `arrived` needs to tell whether something sent now got there. Only a calm link can tell.
    pub fn receipt(&self) -> Option<u64> {
        self.calm.map(|_| self.pings + 1)
    }

    /// Whether the other side has answered a ping that was sent after what this receipt is for.
    pub fn arrived(&self, receipt: u64) -> bool {
        self.pongs >= receipt
    }

    /// When there is something to do next: call `beat` then.
    pub fn next(&self) -> Instant {
        let ask = match self.calm {
            Some(silence) => self.heard.max(self.asked.unwrap_or(self.heard)) + silence,
            None => (self.sent + self.every).min(self.heard + self.silent),
        };
        [self.prove_at, self.answer_by].into_iter().flatten().fold(ask, Instant::min)
    }

    /// What is due now, if anything.
    pub fn beat(&self, now: Instant) -> Option<Beat> {
        if self.answer_by.is_some_and(|by| now >= by) {
            return Some(Beat::Unanswered);
        }
        if self.calm.is_none() && now >= self.heard + self.silent {
            return Some(Beat::Silent);
        }
        (now >= self.next()).then_some(Beat::Ask)
    }
}

/// How long a ping by the clock may go unanswered, or one because someone looks.
pub const ANSWER_WITHIN: Duration = PONG_TIMEOUT;
/// How long one on a calm link may. It goes along with other messages, and it or its answer can wait behind the largest
/// one, a copied picture, for this long on weak Wi-Fi. What did not arrive is sent again, so there is no hurry.
const PROOF_WITHIN: Duration = Duration::from_secs(15);

/// How long a network with half a megabit a second takes for this many bytes.
pub fn time_for(bytes: usize) -> Duration {
    Duration::from_millis(bytes as u64 / 64)
}

#[cfg(test)]
mod tests {
    use super::*;

    const S: Duration = Duration::from_secs(1);

    /// Runs one side for `time` against a side that answers every ping at once. Returns how often it asked.
    fn ask_for(pulse: &mut Pulse, start: Instant, time: Duration) -> u32 {
        let mut asked = 0;
        loop {
            let now = pulse.next();
            if now >= start + time {
                return asked;
            }
            assert_eq!(pulse.beat(now), Some(Beat::Ask), "{pulse:?}");
            pulse.asked(now, pulse.answer_within());
            pulse.heard(now);
            pulse.answered();
            asked += 1;
        }
    }

    #[test]
    fn a_calm_link_rests() {
        let start = Instant::now();
        let hour = 3_600 * S;
        assert_eq!(ask_for(&mut Pulse::new(start), start, hour), 143);
        let mut calm = Pulse::new(start);
        calm.calm(600 * S);
        assert_eq!(ask_for(&mut calm, start, hour), 5);
    }

    #[test]
    fn without_calm_it_keeps_the_old_time() {
        let start = Instant::now();
        let mut pulse = Pulse::new(start);
        pulse.sent(start + S, true);
        assert_eq!(pulse.beat(start + 25 * S), None);
        assert_eq!(pulse.beat(start + 26 * S), Some(Beat::Ask));
        pulse.asked(start + 26 * S, ANSWER_WITHIN);
        assert_eq!(pulse.beat(start + 30 * S), None);
        assert_eq!(pulse.beat(start + 31 * S), Some(Beat::Unanswered));
        // It can't tell what arrived, because it doesn't ask about it.
        assert_eq!(pulse.receipt(), None);
        // Sending all the time doesn't hide that nothing comes back.
        let mut talking = Pulse::new(start);
        talking.sent(start + 59 * S, true);
        assert_eq!(talking.beat(start + 59 * S), None);
        assert_eq!(talking.beat(start + 60 * S), Some(Beat::Silent));
    }

    #[test]
    fn a_link_through_a_server_has_its_own_times() {
        let start = Instant::now();
        let mut pulse = Pulse::new(start);
        pulse.by_clock(50 * S, 115 * S);
        assert_eq!(pulse.beat(start + 49 * S), None);
        assert_eq!(pulse.beat(start + 50 * S), Some(Beat::Ask));
        // An answer may come late.
        pulse.asked(start + 50 * S, 115 * S);
        assert_eq!(pulse.beat(start + 99 * S), None);
        assert_eq!(pulse.beat(start + 100 * S), Some(Beat::Ask));
        pulse.asked(start + 100 * S, 115 * S);
        assert_eq!(pulse.beat(start + 114 * S), None);
        assert_eq!(pulse.beat(start + 115 * S), Some(Beat::Silent));
        pulse.heard(start + 114 * S);
        assert_eq!(pulse.beat(start + 115 * S), None);
        assert_eq!(pulse.next(), start + 150 * S);
    }

    #[test]
    fn what_was_sent_is_asked_about_at_once() {
        let start = Instant::now();
        let mut pulse = Pulse::new(start);
        pulse.calm(600 * S);
        let receipt = pulse.receipt().unwrap();
        pulse.sent(start + S, true);
        assert_eq!(pulse.beat(start + S), Some(Beat::Ask));
        pulse.asked(start + S, ANSWER_WITHIN);
        assert!(!pulse.arrived(receipt));
        // Another frame shows that the other side is there, not that it got this.
        pulse.heard(start + S);
        assert!(!pulse.arrived(receipt));
        pulse.heard(start + S);
        pulse.answered();
        assert!(pulse.arrived(receipt));
        // The next one is not proven by that.
        let next = pulse.receipt().unwrap();
        assert!(!pulse.arrived(next));
    }

    #[test]
    fn a_side_that_left_is_noticed_within_seconds() {
        let start = Instant::now();
        let mut pulse = Pulse::new(start);
        pulse.calm(600 * S);
        pulse.sent(start + 300 * S, true);
        pulse.asked(start + 300 * S, pulse.answer_within());
        // Sending more, or asking again, doesn't give it more time.
        pulse.sent(start + 303 * S, true);
        pulse.asked(start + 304 * S, pulse.answer_within());
        assert_eq!(pulse.next(), start + 315 * S);
        // Someone looks: now it has to hurry.
        pulse.asked(start + 306 * S, ANSWER_WITHIN);
        assert_eq!(pulse.beat(start + 310 * S), None);
        assert_eq!(pulse.beat(start + 311 * S), Some(Beat::Unanswered));
    }

    #[test]
    fn the_largest_message_gets_through_weak_wifi() {
        assert!(time_for(crate::MAX_PICTURE * 4 / 3) <= Pulse { calm: Some(S), ..Pulse::new(Instant::now()) }.answer_within());
        assert_eq!(Pulse::new(Instant::now()).answer_within(), ANSWER_WITHIN);
    }

    #[test]
    fn many_messages_share_a_ping() {
        let start = Instant::now();
        let mut pulse = Pulse::new(start);
        pulse.calm(600 * S);
        let mut asked = 0;
        for step in 0..1_000 {
            let now = start + step * Duration::from_millis(10);
            pulse.sent(now, true);
            if pulse.beat(now) == Some(Beat::Ask) {
                pulse.asked(now, ANSWER_WITHIN);
                pulse.heard(now);
                pulse.answered();
                asked += 1;
            }
        }
        // Ten seconds of them.
        assert_eq!(asked, 5);
        // What went out after the last ping is still asked about.
        assert_eq!(pulse.next(), start + 10 * S);
    }

    #[test]
    fn sound_and_answers_ask_nothing() {
        let start = Instant::now();
        let mut pulse = Pulse::new(start);
        pulse.calm(600 * S);
        pulse.sent(start + S, false);
        assert_eq!(pulse.beat(start + 2 * S), None);
        // Nor do they put off the time to ask.
        assert_eq!(pulse.next(), start + 600 * S);
    }

    #[test]
    fn a_calm_link_can_go_back() {
        let start = Instant::now();
        let mut pulse = Pulse::new(start);
        pulse.calm(600 * S);
        pulse.sent(start, true);
        pulse.steady();
        assert_eq!(pulse.beat(start + S), None);
        assert_eq!(pulse.next(), start + 25 * S);
    }
}
