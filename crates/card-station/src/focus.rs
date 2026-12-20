//! Keeping a locked focus sharp while scanning (legacy `station/scanner.py`: `_count_capture`,
//! `_check_sharpness_drop`, `_run_focus_probe`, `_start_focus_check`, `_run_focus_check`,
//! `_check_focus_drift`).
//!
//! With a lens locked by a sweep, the best position still drifts: the pile grows towards the
//! camera, the lens warms up. Four things follow it:
//! - **probe** every `refocus_every` captures: one step one way, kept when clearly sharper;
//! - **check before the first card** of a scanning run: both ways, up to 3 steps (a lock one step
//!   off once blurred the first 10 cards of a run until the probe found it);
//! - **sharpness drop** (`refocus_on_drop`): the last 3 cards far blurrier than the ones before
//!   them - a full sweep;
//! - **drift**: a still card blurry for 3 s - a full sweep.
//!
//! The decisions ([`FocusRuns`]) are kept apart from the camera, and the probe and the check run
//! against a [`Lens`], so they are tested without one.

use std::collections::VecDeque;
use std::time::{Duration, Instant};

/// One probe step, in the camera's focus units.
pub const PROBE_STEP: i64 = 10;
/// A position must be this much sharper to be kept (noise between frames is ~5 %).
pub const KEEP_MARGIN: f64 = 1.12;
/// The check before the first card follows an improvement this many steps at most.
pub const CHECK_MAX_STEPS: usize = 3;
/// A picture that changed this much (mean of a 16x16 grey thumbnail, 0-255) while the lens moved
/// is another card: the comparison says nothing. One focus step changes it by ~1.
pub const DISTURBED_DIFF: f64 = 10.0;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FocusJob {
    Sweep(&'static str),
    Probe,
    Check,
}

/// The lens, as the probe and the check see it.
pub trait Lens {
    /// Move to `pos` and wait for the picture to show it.
    fn move_to(&mut self, pos: i64);
    /// The card's sharpness now (median of a few frames) and a 16x16 grey thumbnail of it.
    fn measure(&mut self) -> Option<(f64, [u8; 256])>;
}

pub fn thumb_diff(a: &[u8; 256], b: &[u8; 256]) -> f64 {
    a.iter().zip(b.iter()).map(|(x, y)| (*x as f64 - *y as f64).abs()).sum::<f64>() / 256.0
}

/// What a probe or a check found.
#[derive(Debug, Clone, PartialEq)]
pub struct Moved {
    pub from: i64,
    /// Where the lens is left (`from` when nothing better was found).
    pub to: i64,
    /// Another card came into view meanwhile: nothing was decided.
    pub disturbed: bool,
    /// Sharpness at `from` and at the best position tried.
    pub here: f64,
    pub best: f64,
}

/// One step `direction` (turned round at the end of the range); kept when `KEEP_MARGIN` sharper.
/// Returns what was found and the direction for the next probe (kept after an improvement,
/// turned round after none, unchanged when disturbed).
pub fn probe(lens: &mut dyn Lens, start: i64, range: (i64, i64), direction: i64) -> (Moved, i64) {
    let (lo, hi) = range;
    let mut direction = if direction >= 0 { 1 } else { -1 };
    if !(lo..=hi).contains(&(start + direction * PROBE_STEP)) {
        direction = -direction;
    }
    let target = start + direction * PROBE_STEP;
    let Some((here, before)) = lens.measure() else {
        return (Moved { from: start, to: start, disturbed: false, here: 0.0, best: 0.0 }, direction);
    };
    lens.move_to(target);
    let (there, after) = lens.measure().unwrap_or((0.0, before));
    let disturbed = thumb_diff(&before, &after) > DISTURBED_DIFF;
    if !disturbed && there > here * KEEP_MARGIN {
        return (Moved { from: start, to: target, disturbed, here, best: there }, direction);
    }
    lens.move_to(start);
    let next = if disturbed { direction } else { -direction };
    (Moved { from: start, to: start, disturbed, here, best: there }, next)
}

/// Both ways from `start` (the preferred one first), following an improvement up to
/// `CHECK_MAX_STEPS`; the lens ends on the sharpest position found, or back at `start` when
/// another card came into view. Returns the result and the direction that helped (if any).
pub fn check(lens: &mut dyn Lens, start: i64, range: (i64, i64), preferred: i64) -> (Moved, Option<i64>) {
    let (lo, hi) = range;
    let Some((here, reference)) = lens.measure() else {
        return (Moved { from: start, to: start, disturbed: false, here: 0.0, best: 0.0 }, None);
    };
    let (mut best, mut best_score) = (start, here);
    let mut found = None;
    let mut disturbed = false;
    let first = if preferred >= 0 { 1 } else { -1 };
    'ways: for direction in [first, -first] {
        for _ in 0..CHECK_MAX_STEPS {
            let pos = best + direction * PROBE_STEP;
            if !(lo..=hi).contains(&pos) {
                break;
            }
            lens.move_to(pos);
            let Some((score, thumb)) = lens.measure() else { break };
            if thumb_diff(&reference, &thumb) > DISTURBED_DIFF {
                disturbed = true;
                break 'ways;
            }
            if score <= best_score * KEEP_MARGIN {
                break;
            }
            best = pos;
            best_score = score;
            found = Some(direction);
        }
        if found.is_some() {
            break; // sharper this way: the other way need not be tried
        }
    }
    let to = if disturbed { start } else { best };
    lens.move_to(to);
    (Moved { from: start, to, disturbed, here, best: best_score }, if disturbed { None } else { found })
}

/// What the scanner knows when it decides (all from its state).
#[derive(Debug, Clone, Copy)]
pub struct FocusContext {
    pub locked: Option<i64>,
    pub range: Option<(i64, i64)>,
    pub busy: bool,
    pub refocus_every: i32,
    pub refocus_on_drop: f64,
}

impl FocusContext {
    fn lens_settable(&self) -> bool {
        self.locked.is_some() && self.range.is_some() && !self.busy
    }
}

/// The counts and timings behind the decisions.
#[derive(Debug)]
pub struct FocusRuns {
    pub captures_since_focus: u32,
    pub check_due: bool,
    pub probe_direction: i64,
    /// The sharpness of the last captured cards (`capture_sharpness`).
    pub capture_sharpness: VecDeque<f64>,
    pub last_sweep: Option<Instant>,
    pub out_of_focus_since: Option<Instant>,
}

impl Default for FocusRuns {
    fn default() -> Self {
        Self {
            captures_since_focus: 0,
            check_due: false,
            probe_direction: 1,
            capture_sharpness: VecDeque::with_capacity(24),
            last_sweep: None,
            out_of_focus_since: None,
        }
    }
}

/// Below this (median of the cards before) the cards are too soft to judge a drop on.
pub const DROP_MIN_BASELINE: f64 = 600.0;

fn since(t: Option<Instant>, now: Instant) -> Duration {
    t.map(|t| now.saturating_duration_since(t)).unwrap_or(Duration::MAX)
}

impl FocusRuns {
    /// Scanning switched on or off: a run counts its captures from zero, and its first card gets
    /// the focus check.
    pub fn scanning(&mut self, on: bool) {
        if on {
            self.captures_since_focus = 0;
            self.check_due = true;
        } else {
            self.check_due = false;
        }
    }

    pub fn swept(&mut self, now: Instant) {
        self.last_sweep = Some(now);
        self.captures_since_focus = 0;
        self.out_of_focus_since = None;
    }

    /// The first card of a run is ready: the focus job that runs first, if any (the capture waits;
    /// the card settles again after it). Asked once per run.
    /// - No focus locked on a camera that can be focused: a sweep on this card, which locks the
    ///   sharpest position and keeps it (else the run scans on continuous autofocus, which hunts on
    ///   every new card and leaves some blurred - and no check below ever runs);
    /// - locked: the check, but not with the probe off (`refocus_every` 0), nor right after a sweep.
    pub fn first_card_check(&mut self, ctx: &FocusContext, now: Instant) -> Option<FocusJob> {
        if !std::mem::take(&mut self.check_due) || ctx.busy {
            return None;
        }
        if ctx.locked.is_none() && ctx.range.is_some() {
            return Some(FocusJob::Sweep("no focus locked: first card of the run"));
        }
        if ctx.refocus_every <= 0 || !ctx.lens_settable() || since(self.last_sweep, now) < Duration::from_secs(30) {
            return None;
        }
        self.captures_since_focus = 0; // the check counts as the run's first probe
        Some(FocusJob::Check)
    }

    /// After a capture of a card (its sharpness, measured as the sweep measures): the job due, if any.
    pub fn captured(&mut self, sharpness: Option<f64>, ctx: &FocusContext, now: Instant) -> Option<FocusJob> {
        self.captures_since_focus += 1;
        if let Some(s) = sharpness.filter(|s| s.is_finite()) {
            if self.capture_sharpness.len() == 24 {
                self.capture_sharpness.pop_front();
            }
            self.capture_sharpness.push_back(s);
        }
        if let Some(job) = self.sharpness_dropped(ctx, now) {
            return Some(job);
        }
        if ctx.refocus_every > 0 && self.captures_since_focus >= ctx.refocus_every as u32 && ctx.lens_settable() {
            self.captures_since_focus = 0;
            return Some(FocusJob::Probe);
        }
        None
    }

    /// The last 3 cards all below `refocus_on_drop` x the median of the ones before (at least 8
    /// cards, a baseline that isn't too soft, at most once a minute).
    fn sharpness_dropped(&mut self, ctx: &FocusContext, now: Instant) -> Option<FocusJob> {
        let ratio = ctx.refocus_on_drop;
        if ratio <= 0.0 || !ctx.lens_settable() || since(self.last_sweep, now) < Duration::from_secs(60) {
            return None;
        }
        let history: Vec<f64> = self.capture_sharpness.iter().copied().collect();
        if history.len() < 8 {
            return None;
        }
        let (before, recent) = history.split_at(history.len() - 3);
        let mut before = before.to_vec();
        before.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
        let median = before[before.len() / 2];
        if median < DROP_MIN_BASELINE || !recent.iter().all(|v| *v < ratio * median) {
            return None;
        }
        tracing::warn!(
            "The last 3 cards were much blurrier than before (sharpness {:.0}, {:.0}, {:.0} against {median:.0}): refocusing",
            recent[0], recent[1], recent[2]
        );
        self.capture_sharpness.clear(); // the next ones are judged against the new focus
        Some(FocusJob::Sweep("sharpness dropped"))
    }

    /// A frame with a card: a still card that stays blurry for 3 s gets a sweep (at most every 15 s).
    pub fn drift(&mut self, ctx: &FocusContext, in_focus: bool, still: bool, now: Instant) -> Option<FocusJob> {
        if !ctx.lens_settable() {
            return None;
        }
        if in_focus || !still {
            self.out_of_focus_since = None;
            return None;
        }
        let since_blurry = *self.out_of_focus_since.get_or_insert(now);
        if now.saturating_duration_since(since_blurry) > Duration::from_secs(3)
            && since(self.last_sweep, now) > Duration::from_secs(15)
        {
            self.out_of_focus_since = None;
            return Some(FocusJob::Sweep("card out of focus"));
        }
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A lens whose picture is sharpest at `best` (falling off by distance), the card's thumbnail
    /// changing to another card's after `swap_after` moves.
    struct SimLens {
        pos: i64,
        best: i64,
        moves: usize,
        swap_after: Option<usize>,
    }
    impl Lens for SimLens {
        fn move_to(&mut self, pos: i64) {
            self.pos = pos;
            self.moves += 1;
        }
        fn measure(&mut self) -> Option<(f64, [u8; 256])> {
            let d = (self.pos - self.best).abs() as f64;
            let thumb = if self.swap_after.is_some_and(|n| self.moves >= n) { [200u8; 256] } else { [50u8; 256] };
            Some((2000.0 / (1.0 + d / 8.0), thumb))
        }
    }

    fn ctx() -> FocusContext {
        FocusContext { locked: Some(400), range: Some((300, 650)), busy: false, refocus_every: 5, refocus_on_drop: 0.5 }
    }

    #[test]
    fn a_probe_keeps_a_sharper_step_and_turns_round_after_none() {
        let mut lens = SimLens { pos: 400, best: 420, moves: 0, swap_after: None };
        let (m, dir) = probe(&mut lens, 400, (300, 650), 1);
        assert_eq!((m.to, dir), (410, 1));
        assert_eq!(lens.pos, 410);
        // The wrong way: back where it was, the next probe tries the other way
        let mut lens = SimLens { pos: 400, best: 420, moves: 0, swap_after: None };
        let (m, dir) = probe(&mut lens, 400, (300, 650), -1);
        assert_eq!((m.to, dir), (400, 1));
        assert_eq!(lens.pos, 400);
        // At the end of the range it turns round
        let mut lens = SimLens { pos: 650, best: 600, moves: 0, swap_after: None };
        let (m, _) = probe(&mut lens, 650, (300, 650), 1);
        assert_eq!(m.to, 640);
    }

    #[test]
    fn a_card_dropped_during_a_probe_decides_nothing() {
        let mut lens = SimLens { pos: 400, best: 420, moves: 0, swap_after: Some(1) };
        let (m, dir) = probe(&mut lens, 400, (300, 650), 1);
        assert!(m.disturbed);
        assert_eq!((m.to, lens.pos, dir), (400, 400, 1));
    }

    #[test]
    fn the_check_follows_an_improvement_both_ways() {
        // Best is 25 below: the preferred way (up) finds nothing, the other way takes 2 steps
        let mut lens = SimLens { pos: 400, best: 375, moves: 0, swap_after: None };
        let (m, found) = check(&mut lens, 400, (300, 650), 1);
        assert_eq!((m.to, found, lens.pos), (380, Some(-1), 380));
        // Already sharpest: stays
        let mut lens = SimLens { pos: 400, best: 400, moves: 0, swap_after: None };
        let (m, found) = check(&mut lens, 400, (300, 650), 1);
        assert_eq!((m.to, found, lens.pos), (400, None, 400));
        // At most CHECK_MAX_STEPS
        let mut lens = SimLens { pos: 400, best: 440, moves: 0, swap_after: None };
        let (m, _) = check(&mut lens, 400, (300, 650), 1);
        assert_eq!(m.to, 400 + PROBE_STEP * CHECK_MAX_STEPS as i64);
        // A card moved meanwhile: back to the start
        let mut lens = SimLens { pos: 400, best: 430, moves: 0, swap_after: Some(2) };
        let (m, found) = check(&mut lens, 400, (300, 650), 1);
        assert!(m.disturbed);
        assert_eq!((m.to, found, lens.pos), (400, None, 400));
    }

    #[test]
    fn a_probe_every_n_captures_and_the_check_once_per_run() {
        let now = Instant::now();
        let mut runs = FocusRuns::default();
        runs.scanning(true);
        assert_eq!(runs.first_card_check(&ctx(), now), Some(FocusJob::Check));
        assert_eq!(runs.first_card_check(&ctx(), now), None, "once per run");
        let jobs: Vec<_> = (0..10).map(|_| runs.captured(Some(1000.0), &ctx(), now)).collect();
        assert_eq!(jobs.iter().filter(|j| **j == Some(FocusJob::Probe)).count(), 2);
        assert_eq!(jobs[4], Some(FocusJob::Probe));
        // Off: never; no lens lock: never
        let mut off = ctx();
        off.refocus_every = 0;
        let mut runs = FocusRuns::default();
        runs.scanning(true);
        assert_eq!(runs.first_card_check(&off, now), None);
        assert!((0..10).all(|_| runs.captured(Some(1000.0), &off, now).is_none()));
        let mut unlocked = ctx();
        unlocked.locked = None;
        assert!((0..10).all(|_| runs.captured(Some(1000.0), &unlocked, now).is_none()));
        // Not right after a sweep
        let mut runs = FocusRuns::default();
        runs.swept(now);
        runs.scanning(true);
        assert_eq!(runs.first_card_check(&ctx(), now + Duration::from_secs(5)), None);
    }

    #[test]
    fn a_run_without_a_focus_lock_sweeps_on_its_first_card() {
        let now = Instant::now();
        let mut unlocked = ctx();
        unlocked.locked = None;
        unlocked.refocus_every = 0; // also with the checks off
        let mut runs = FocusRuns::default();
        runs.scanning(true);
        assert!(matches!(runs.first_card_check(&unlocked, now), Some(FocusJob::Sweep(_))));
        assert_eq!(runs.first_card_check(&unlocked, now), None, "once per run");
        // The next run sweeps again only while still unlocked (the sweep found nothing)
        runs.scanning(true);
        assert!(matches!(runs.first_card_check(&unlocked, now), Some(FocusJob::Sweep(_))));
        runs.scanning(true);
        let mut locked = ctx();
        locked.refocus_every = 0;
        assert_eq!(runs.first_card_check(&locked, now), None);
        // A camera without focus control: nothing to sweep
        let mut fixed = unlocked;
        fixed.range = None;
        runs.scanning(true);
        assert_eq!(runs.first_card_check(&fixed, now), None);
        // Not while a focus job runs
        let mut busy = unlocked;
        busy.busy = true;
        runs.scanning(true);
        assert_eq!(runs.first_card_check(&busy, now), None);
    }

    #[test]
    fn three_blurry_cards_in_a_row_bring_a_sweep() {
        let now = Instant::now();
        let mut c = ctx();
        c.refocus_every = 0;
        let mut runs = FocusRuns::default();
        for _ in 0..8 {
            assert!(runs.captured(Some(1500.0), &c, now).is_none());
        }
        assert!(runs.captured(Some(500.0), &c, now).is_none());
        assert!(runs.captured(Some(500.0), &c, now).is_none());
        assert_eq!(runs.captured(Some(500.0), &c, now), Some(FocusJob::Sweep("sharpness dropped")));
        // One sharp card among them: no sweep
        let mut runs = FocusRuns::default();
        for v in [1500.0, 1500.0, 1500.0, 1500.0, 1500.0, 1500.0, 500.0, 1400.0, 500.0, 500.0] {
            assert!(runs.captured(Some(v), &c, now).is_none());
        }
        // Soft cards (plain tokens) are no baseline; off is off
        let mut runs = FocusRuns::default();
        for v in [400.0; 8].into_iter().chain([100.0; 3]) {
            assert!(runs.captured(Some(v), &c, now).is_none());
        }
        c.refocus_on_drop = 0.0;
        let mut runs = FocusRuns::default();
        for v in [1500.0; 8].into_iter().chain([100.0; 3]) {
            assert!(runs.captured(Some(v), &c, now).is_none());
        }
    }

    #[test]
    fn a_still_blurry_card_for_3_seconds_brings_a_sweep() {
        let t = Instant::now();
        let mut runs = FocusRuns::default();
        assert!(runs.drift(&ctx(), false, true, t).is_none());
        assert!(runs.drift(&ctx(), false, true, t + Duration::from_secs(2)).is_none());
        assert_eq!(runs.drift(&ctx(), false, true, t + Duration::from_millis(3100)), Some(FocusJob::Sweep("card out of focus")));
        // Moving, or sharp, starts the wait again
        let mut runs = FocusRuns::default();
        runs.drift(&ctx(), false, true, t);
        runs.drift(&ctx(), false, false, t + Duration::from_secs(2));
        assert!(runs.drift(&ctx(), false, true, t + Duration::from_millis(3100)).is_none());
    }
}
