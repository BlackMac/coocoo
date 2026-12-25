//! Which host is best for the Improver, from the hosts' own records of their load
//! (`stats.history`): no model, no guess, the same values the user sees in the sentence that
//! explains the choice.
//!
//! - **Room** is judged by the median hour of the last [`WINDOW`] hours a host ran: a short peak
//!   does not move a median. An hour's [`pressure`] is above 1 when more work waits than the host
//!   has cores, or less than [`NEED`] memory is free.
//! - **Reachability**: a host without a record for an hour in which another one has one was off or
//!   asleep. An outage that hit all of them says nothing about any, and a single one is no habit.
//! - **Staying** is the default ([`better`]): it moves only from a host that lacks room (or is often
//!   away) to one with plenty, after [`MIN_HOURS`] hours of values of both and [`REST_DAYS`] days
//!   after the last move. As leaving takes a pressure above [`TIGHT`] and arriving one of at most
//!   [`ROOMY`], two hosts that are about the same never pass it back and forth.

use coocoo_proto::{HostChoice, LoadHistory, LoadHour};

/// Free memory the Improver should find, in bytes: omp, its tools and some air.
const NEED: f64 = 3.0 * GB;
const GB: f64 = 1024.0 * 1024.0 * 1024.0;
const WINDOW: usize = 72;
const PRESENCE_DAYS: i64 = 7;
pub(super) const MIN_HOURS: usize = 24;
pub(super) const REST_DAYS: i64 = 7;
const TIGHT: f64 = 1.0;
const ROOMY: f64 = 0.5;
/// Share of the hours away, in at least [`GAPS`] separate gaps, that rules a host out.
const AWAY: f64 = 0.1;
const GAPS: usize = 2;

/// A host the Improver could run on.
#[derive(Debug, Clone)]
pub(super) struct Candidate {
    pub host_id: String,
    pub name: String,
    pub history: LoadHistory,
}

/// What a candidate's values come to.
#[derive(Debug)]
struct Seen<'a> {
    host: &'a Candidate,
    /// Hours the medians are of.
    hours: usize,
    pressure: f64,
    load: f64,
    free: f64,
    /// Share of the hours it was away while another host ran.
    away: f64,
    gaps: usize,
}

fn pressure(h: &LoadHour, cores: u32) -> f64 {
    let load = h.load / f64::from(cores.max(1));
    load.max(NEED / (h.mem_free as f64).max(1.0))
}

fn median(mut values: Vec<f64>) -> f64 {
    values.sort_by(f64::total_cmp);
    match values.len() {
        0 => 0.0,
        n if n % 2 == 1 => values[n / 2],
        n => f64::midpoint(values[n / 2 - 1], values[n / 2]),
    }
}

impl Seen<'_> {
    fn often_away(&self) -> bool {
        self.away >= AWAY && self.gaps >= GAPS
    }

    /// “load 1.1 on 16 cores, 100 of 128 GB free”.
    fn values(&self) -> String {
        let total = self.host.history.mem_total as f64 / GB;
        // Small numbers need the decimal, large ones hide behind it.
        let gb = |v: f64| if total < 100.0 { format!("{v:.1}") } else { format!("{v:.0}") };
        format!("load {:.1} on {} cores, {} of {} GB free", self.load, self.host.history.cpu_count, gb(self.free / GB), gb(total))
    }

    fn named(&self) -> String {
        let away = if self.often_away() { format!(", away {:.0} % of the time", self.away * 100.0) } else { String::new() };
        format!("{}: {}{away}", self.host.name, self.values())
    }
}

/// The values of every host, looked at together.
fn look(all: &[Candidate]) -> Vec<Seen<'_>> {
    let latest = all.iter().filter_map(|c| c.history.hours.last()).map(|h| h.hour).max().unwrap_or_default();
    let from = latest - PRESENCE_DAYS * 24;
    let mut somebody: Vec<i64> = all.iter().flat_map(|c| &c.history.hours).map(|h| h.hour).filter(|h| *h >= from).collect();
    somebody.sort_unstable();
    somebody.dedup();
    all.iter()
        .map(|host| {
            let hours = &host.history.hours;
            let recent = &hours[hours.len().saturating_sub(WINDOW)..];
            let cores = host.history.cpu_count;
            let (mut expected, mut missing, mut gaps, mut before) = (0usize, 0usize, 0usize, true);
            // Before its first record its Coocoo kept none.
            if let Some(first) = hours.first() {
                for hour in somebody.iter().filter(|h| **h >= first.hour) {
                    let here = hours.binary_search_by_key(hour, |h| h.hour).is_ok();
                    expected += 1;
                    missing += usize::from(!here);
                    gaps += usize::from(!here && before);
                    before = here;
                }
            }
            Seen {
                host,
                hours: recent.len(),
                pressure: median(recent.iter().map(|h| pressure(h, cores)).collect()),
                load: median(recent.iter().map(|h| h.load).collect()),
                free: median(recent.iter().map(|h| h.mem_free as f64).collect()),
                away: missing as f64 / expected.max(1) as f64,
                gaps,
            }
        })
        .collect()
}

fn basis(seen: &[&Seen]) -> String {
    let hours = seen.iter().map(|s| s.hours).min().unwrap_or_default();
    match hours {
        0 | 1 => "Measured just now; there are no values over time yet.".to_owned(),
        h if h < MIN_HOURS => format!("Medians of only {h} hours so far."),
        h => format!("Medians of the last {h} hours."),
    }
}

fn choice(best: &Seen, say: &str, all: &[Seen]) -> HostChoice {
    let others: Vec<String> = all.iter().filter(|s| s.host.host_id != best.host.host_id).map(Seen::named).collect();
    let others = if others.is_empty() { String::new() } else { format!(" ({})", others.join("; ")) };
    HostChoice {
        host_id: best.host.host_id.clone(),
        host_name: best.host.name.clone(),
        why: format!("{} {say}: {}{others}. {}", best.host.name, best.values(), basis(&all.iter().collect::<Vec<_>>())),
    }
}

/// What the user reads next to each host.
pub(super) fn values(all: &[Candidate]) -> Vec<String> {
    let line = |s: Seen| {
        let named = s.named();
        named.split_once(": ").map(|(_, values)| values.to_owned()).unwrap_or(named)
    };
    look(all).into_iter().map(line).collect()
}

/// The best of `all`, for an Improver that is nowhere yet.
pub(super) fn pick(all: &[Candidate]) -> Option<HostChoice> {
    let seen = look(all);
    let best = seen.iter().min_by(|a, b| a.often_away().cmp(&b.often_away()).then(a.pressure.total_cmp(&b.pressure)))?;
    let say = match seen.iter().any(|s| s.pressure < best.pressure) {
        _ if all.len() == 1 => "is the only one available",
        true => "is the best one that is always there",
        false => "has the most room",
    };
    Some(choice(best, say, &seen))
}

/// Where the Improver on `current` should be: there, or (`true`) on another host, which takes a
/// lasting and clear reason. `None`: `current` has no values.
pub(super) fn better(all: &[Candidate], current: &str, moved_at: Option<i64>, now: i64) -> Option<(HostChoice, bool)> {
    let seen = look(all);
    let here = seen.iter().find(|s| s.host.host_id == current)?;
    let stay = |say: &str| Some((choice(here, say, &seen), false));
    let lacking = here.pressure > TIGHT;
    if !lacking && !here.often_away() {
        return stay("has room enough, so it stays there");
    }
    let fits = |s: &&Seen| s.host.host_id != current && s.pressure <= ROOMY && !s.often_away();
    let Some(best) = seen.iter().filter(fits).min_by(|a, b| a.pressure.total_cmp(&b.pressure)) else {
        return stay("is short of room, but no other host has clearly more");
    };
    if here.hours < MIN_HOURS || best.hours < MIN_HOURS {
        return stay("is short of room at the moment; it moves only after a day of such values");
    }
    if moved_at.is_some_and(|at| now - at < REST_DAYS * 86_400_000) {
        return stay("is short of room, but it moved less than a week ago");
    }
    Some((choice(best, "has clearly more room", &seen), true))
}

#[cfg(test)]
mod tests {
    use super::*;

    const DAY: i64 = 86_400_000;

    fn host(id: &str, cores: u32, total: f64, hours: impl IntoIterator<Item = (i64, f64, f64)>) -> Candidate {
        let hours = hours.into_iter().map(|(hour, load, free)| LoadHour { hour, samples: 12, load, mem_free: (free * GB) as u64 }).collect();
        Candidate { host_id: id.into(), name: id.into(), history: LoadHistory { cpu_count: cores, mem_total: (total * GB) as u64, hours } }
    }

    /// A small host at its limit and a big idle one, over the hours `on`.
    fn small(on: impl IntoIterator<Item = i64>) -> Candidate {
        host("small", 8, 32.0, on.into_iter().map(|h| (h, 40.0, 4.0)))
    }

    fn big(on: impl IntoIterator<Item = i64>) -> Candidate {
        host("big", 32, 256.0, on.into_iter().map(|h| (h, 1.0, 240.0)))
    }

    #[test]
    fn it_picks_the_host_with_room_and_says_why() {
        // Both were off from hour 48 to 54.
        let on = || (0..72).filter(|h| !(48..54).contains(h));
        let all = [small(on()), big(on())];
        let best = pick(&all).unwrap();
        assert_eq!(best.host_id, "big");
        assert_eq!(
            best.why,
            "big has the most room: load 1.0 on 32 cores, 240 of 256 GB free (small: load 40.0 on 8 cores, 4.0 of 32.0 GB free). Medians of the last 66 hours."
        );
        let (best, moves) = better(&all, "small", None, 0).unwrap();
        assert!(moves && best.host_id == "big", "{best:?}");
        assert!(!better(&all, "big", None, 0).unwrap().1);
        // Off for the same night on its own: one outage is no habit.
        let all = [small(0..72), big(on())];
        assert_eq!(pick(&all).unwrap().host_id, "big");
        assert!(better(&all, "small", None, 0).unwrap().1);
    }

    #[test]
    fn a_host_that_sleeps_is_out() {
        // Asleep eight hours every night.
        let awake = |days: i64| (0..days * 24).filter(|h| h % 24 >= 8);
        let all = [small(0..96), big(awake(4))];
        let best = pick(&all).unwrap();
        assert!(best.host_id == "small" && best.why.starts_with("small is the best one that is always there") && best.why.contains("away 27 % of the time"), "{best:?}");
        assert!(!better(&all, "small", None, 0).unwrap().1);
        // And one that is only left on a host that is always there.
        let all = [host("laptop", 8, 16.0, awake(4).map(|h| (h, 0.5, 9.0))), big(0..96)];
        assert!(better(&all, "laptop", None, 0).unwrap().1);
        // Its daemon started keeping records only yesterday: that is no absence.
        let all = [small(0..96), big(72..96)];
        assert_eq!(pick(&all).unwrap().host_id, "big");
    }

    #[test]
    fn few_values_are_said_and_move_nothing() {
        let all = [small(5..6), big(5..6)];
        let best = pick(&all).unwrap();
        assert!(best.host_id == "big" && best.why.ends_with("there are no values over time yet."), "{best:?}");
        let all = [small(0..23), big(0..23)];
        assert!(pick(&all).unwrap().why.ends_with("Medians of only 23 hours so far."));
        let (stay, moves) = better(&all, "small", None, 0).unwrap();
        assert!(!moves && stay.why.contains("only after a day"), "{stay:?}");
        assert!(better(&[small(0..24), big(0..24)], "small", None, 0).unwrap().1);
        assert!(pick(&[]).is_none());
        assert!(pick(&[small(0..30)]).unwrap().why.starts_with("small is the only one available: load 40.0"));
    }

    #[test]
    fn a_peak_moves_nothing() {
        // Ten hours of a build that fills the machine, in three days that are quiet otherwise.
        let busy = host("small", 8, 32.0, (0..72).map(|h| if (60..70).contains(&h) { (h, 120.0, 0.6) } else { (h, 2.0, 18.0) }));
        let (stay, moves) = better(&[busy, big(0..72)], "small", None, 0).unwrap();
        assert!(!moves && stay.why.contains("has room enough"), "{stay:?}");
    }

    #[test]
    fn it_never_goes_back_and_forth() {
        // Hosts that are about the same, each a bit short in turn.
        let (a, b) = (host("a", 4, 16.0, (0..72).map(|h| (h, 4.4, 8.0))), host("b", 4, 16.0, (0..72).map(|h| (h, 3.6, 8.0))));
        let (stay, moves) = better(&[a, b], "a", None, 0).unwrap();
        assert!(!moves && stay.why.contains("no other host has clearly more"), "{stay:?}");
        // The load follows it wherever it goes: it moves once a week at most.
        let all = [small(0..72), big(0..72)];
        assert!(!better(&all, "small", Some(0), 7 * DAY - 1).unwrap().1);
        assert!(better(&all, "small", Some(0), 7 * DAY).unwrap().1);
        // Replayed hour by hour over ten weeks with hosts that swap every three days.
        let tight = |id: &str, odd: i64, to: i64| host(id, 4, 16.0, (to - 72..to).map(|h| if (h / 72) % 2 == odd { (h, 20.0, 1.0) } else { (h, 0.4, 12.0) }));
        let (mut at, mut moved, mut moves) = ("a".to_owned(), None, 0);
        for hour in 72..10 * 7 * 24 {
            let now = hour * 3_600_000;
            let all = [tight("a", 0, hour), tight("b", 1, hour)];
            if let (to, true) = better(&all, &at, moved, now).unwrap() {
                (at, moved, moves) = (to.host_id, Some(now), moves + 1);
            }
        }
        assert!((1..=10).contains(&moves), "{moves} moves in ten weeks");
    }
}
