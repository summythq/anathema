//! How long is left. Each stage starts from what it takes on the reference PC, scaled to this one; as soon as a
//! stage reports progress its own measured rate takes over, and a finished stage corrects the guesses for the ones
//! after it.
//!
//! The reference PC is a real one and not a fast one, so that the first figure a person reads is one their PC can
//! keep: a 2014 desktop (Core i7-4790K, 8 threads, SATA SSD), from its runs of 2026-12-18. Measured there: unpack
//! 648 s, translation 1,331 s with the engine of that day, putting together 97 s. The translation figure here is
//! lower because the engine has since learned to translate the biggest programs first, one per core (about a third
//! faster where both were measured, in QEMU); saving to the drive, the startup files and the finish are taken from
//! QEMU runs on NVMe and stretched for SATA, until that PC has run them. A faster PC finishes sooner than first
//! said, and the figure follows it down as soon as there is something to measure.

use crate::model::{Stage, StageState};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Class {
    /// seconds that do not depend on the PC much
    Fixed,
    /// bound by the network
    Net,
    /// bound by the target disk
    Disk,
    /// bound by the processor: scales with the thread count
    Cpu,
}

pub struct Spec {
    pub id: &'static str,
    pub title: &'static str,
    pub class: Class,
    /// seconds on the reference run
    pub reference: f64,
}

/// The stages in order. Ids are the installer's own; `stage_of_step` maps the core's steps onto them. The titles
/// are DESIGN.md 7.2's for the core's steps, never the core's own text.
pub const STAGES: &[Spec] = &[
    Spec { id: "prepare", title: "Preparing the drive…", class: Class::Fixed, reference: 2.0 },
    // 10.1 GB with the range fetch; before any measurement, a 100 Mbit/s line is assumed
    Spec { id: "download", title: "Downloading macOS from Apple…", class: Class::Net, reference: 860.0 },
    Spec { id: "unpack", title: "Unpacking macOS…", class: Class::Disk, reference: 650.0 },
    Spec { id: "translate", title: "Preparing macOS for this PC…", class: Class::Cpu, reference: 900.0 },
    Spec { id: "assemble", title: "Putting the system together…", class: Class::Disk, reference: 100.0 },
    Spec { id: "volume", title: "Saving macOS to the drive…", class: Class::Disk, reference: 250.0 },
    Spec { id: "boot", title: "Preparing the startup files…", class: Class::Fixed, reference: 40.0 },
    // the core writes the volume straight onto its partition (build --target), so what is left here is the boot
    // partition and the partition table
    Spec { id: "write", title: "Finishing the drive…", class: Class::Fixed, reference: 8.0 },
];

/// Which installer stage a step of the core belongs to.
pub fn stage_of_step(step: &str) -> Option<&'static str> {
    // a part of a step ("extract/system", "aot/early", "apfs/volume") belongs to its step
    Some(match step.split('/').next().unwrap_or(step) {
        "catalog" | "license" | "kept" | "download" | "checksum" => "download",
        "extract" => "unpack",
        "aot" | "aot-early" => "translate",
        "root" => "assemble",
        "apfs" | "compress" | "volume" => "volume",
        "kernel" | "esp" => "boot",
        _ => return None,
    })
}

/// Whether the end of this step of the core is the end of its stage: a stage made of several steps (catalog,
/// license and download are one to the user) is over with its last one.
pub fn closes_stage(step: &str) -> bool {
    !matches!(step, "catalog" | "license" | "kernel")
}

const REFERENCE_THREADS: f64 = 8.0;
/// The reference PC has a SATA SSD. Until this PC's drive has been measured it is taken to be like it; the first
/// disk-bound stage that finishes says what it really is (an NVMe drive: well under half).
const DISK_GUESS: f64 = 1.0;

pub struct Estimator {
    threads: f64,
    /// measured time / reference time of the disk-bound stages that have finished
    disk: Option<f64>,
    /// recent rate per stage: (time, done) samples of the last half minute
    samples: Vec<Vec<(f64, u64)>>,
    shown: Option<f64>,
    best_fraction: f32,
}

impl Estimator {
    pub fn new(threads: usize) -> Self {
        Estimator { threads: threads.max(1) as f64, disk: None, samples: vec![vec![]; STAGES.len()], shown: None, best_fraction: 0.0 }
    }

    fn scaled(&self, spec: &Spec) -> f64 {
        match spec.class {
            Class::Fixed | Class::Net => spec.reference,
            Class::Disk => spec.reference * self.disk.unwrap_or(DISK_GUESS),
            // more threads help, but not linearly: a few huge programs set a floor
            Class::Cpu => spec.reference * (REFERENCE_THREADS / self.threads).powf(0.85).clamp(0.2, 4.0),
        }
    }

    /// A progress report for stage `i` at time `now` (seconds, any epoch).
    pub fn sample(&mut self, i: usize, now: f64, done: u64) {
        let s = &mut self.samples[i];
        if s.last().is_some_and(|&(_, d)| done < d) {
            s.clear(); // the stage started counting something else
        }
        s.push((now, done));
        let keep_from = now - 30.0;
        if s.len() > 2 {
            let cut = s.iter().position(|&(t, _)| t >= keep_from).unwrap_or(s.len() - 2).min(s.len() - 2);
            s.drain(..cut);
        }
    }

    /// Stage `i` starts to count something else, from a number that is not known yet.
    pub fn recount(&mut self, i: usize) {
        self.samples[i].clear();
    }

    /// Units per second over the recent past, once there is enough to say. None once nothing has moved for a while: the
    /// speed it had says nothing any more.
    pub fn rate(&self, i: usize, now: f64) -> Option<f64> {
        let s = &self.samples[i];
        let (&(t0, d0), &(t1, d1)) = (s.first()?, s.last()?);
        (t1 - t0 >= 3.0 && d1 > d0 && now - t1 < 10.0).then(|| (d1 - d0) as f64 / (t1 - t0))
    }

    /// A stage finished after `secs`: later stages of its kind learn from it.
    pub fn finished(&mut self, i: usize, secs: f64) {
        let spec = &STAGES[i];
        if spec.class == Class::Disk && secs > 5.0 {
            let f = (secs / spec.reference).clamp(0.02, 5.0);
            self.disk = Some(match self.disk {
                Some(old) => old * 0.4 + f * 0.6,
                None => f,
            });
        }
    }

    /// Fills in `left` and `rate` of every stage and returns (seconds left in all, whether that is still a
    /// rough guess, fraction done).
    pub fn update(&mut self, stages: &mut [Stage], now: f64) -> (f64, bool, f32) {
        let mut left_all = 0.0;
        let mut spent = 0.0;
        let mut measured = false;
        for (i, st) in stages.iter_mut().enumerate() {
            let Some(spec) = STAGES.get(i) else { continue };
            let guess = self.scaled(spec);
            st.left = match st.state {
                StageState::Done | StageState::Failed => 0.0,
                StageState::Pending => guess,
                StageState::Active => {
                    let by_guess = (guess - st.secs).max(guess * 0.04);
                    st.rate = self.rate(i, now);
                    match st.rate {
                        Some(r) if st.total > st.done => {
                            measured = true;
                            let by_rate = (st.total - st.done) as f64 / r;
                            // early progress says little about the rest (the first programs are the small
                            // ones): trust the measurement more as the stage goes on
                            let done = st.done as f64 / st.total as f64;
                            let w = if spec.class == Class::Net { 1.0 } else { (0.25 + done * 1.5).min(1.0) };
                            by_rate * w + by_guess * (1.0 - w)
                        }
                        _ if st.total > 0 && st.done >= st.total => 0.5,
                        _ => by_guess,
                    }
                }
            };
            if st.state != StageState::Pending {
                spent += st.secs;
            }
            left_all += st.left;
        }
        measured |= self.disk.is_some();
        let _ = now;
        // the shown figure follows the computed one smoothly, so it does not jitter with every sample
        let shown = match self.shown {
            Some(prev) => prev + (left_all - prev) * 0.25,
            None => left_all,
        };
        self.shown = Some(shown);
        let fraction = if spent + shown > 0.0 { (spent / (spent + shown)) as f32 } else { 0.0 };
        self.best_fraction = self.best_fraction.max(fraction.min(0.995));
        (shown, !measured, self.best_fraction)
    }

    /// Before anything runs: what a PC with this many threads usually needs.
    pub fn typical(threads: usize) -> f64 {
        let e = Estimator::new(threads);
        STAGES.iter().map(|s| e.scaled(s)).sum()
    }
}

/// What the whole installation usually takes, from the installations measured so far.
pub const IN_ALL: &str = "usually 12 to 70 minutes";

/// What is said about the time left in the running step. Nothing until the rate has held for a minute, never a longer
/// time than was said before for the same step, and "waiting" when a download stands still.
#[derive(Default)]
pub struct Calm {
    step: usize,
    total: u64,
    samples: std::collections::VecDeque<(f64, u64)>,
    /// the shortest wording shown for this step, as an index into LEFT
    cap: Option<usize>,
    shown: Option<usize>,
    best_rate: f64,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum StepTime {
    Unknown,
    Left(&'static str),
    Waiting,
}

const LEFT: [(f64, &str); 5] = [(300.0, "a few minutes"), (900.0, "about 10 minutes"), (1500.0, "about 20 minutes"), (2700.0, "about half an hour"), (f64::MAX, "more than half an hour")];

impl Calm {
    /// `download`: the step fetches or copies bytes, so standing still is worth saying.
    pub fn see(&mut self, step: usize, now: f64, done: u64, total: u64, download: bool) -> StepTime {
        if step != self.step {
            *self = Calm { step, ..Calm::default() };
        }
        // a new total (another part of the step appeared) or a count that started again: measure afresh. A download that
        // loses the last pieces with its connection has not started again: it is waited for
        if total != self.total || self.samples.back().is_some_and(|&(_, d)| done < d.saturating_sub(total / 50)) {
            self.total = total;
            self.samples.clear();
            self.shown = None;
            self.best_rate = 0.0;
        }
        if self.samples.back().is_none_or(|&(t, _)| now - t >= 1.0) {
            self.samples.push_back((now, done));
        }
        while self.samples.len() > 2 && self.samples[1].0 <= now - 60.0 {
            self.samples.pop_front();
        }
        if total == 0 || done >= total {
            return StepTime::Unknown;
        }
        let at = |t: f64| self.samples.iter().rev().find(|s| s.0 <= t).map(|s| s.1);
        if let Some(before) = at(now - 30.0) {
            let rate = done.saturating_sub(before) as f64 / 30.0;
            if download && rate < (self.best_rate * 0.05).max(20_000.0) {
                self.shown = None;
                return StepTime::Waiting;
            }
            self.best_rate = self.best_rate.max(rate);
        }
        let (Some(a), Some(b), Some(c)) = (at(now - 60.0), at(now - 40.0), at(now - 20.0)) else {
            return self.shown.map_or(StepTime::Unknown, |i| StepTime::Left(LEFT[i].1));
        };
        let parts = [b.saturating_sub(a), c.saturating_sub(b), done.saturating_sub(c)];
        let (low, high) = (*parts.iter().min().unwrap(), *parts.iter().max().unwrap());
        let mean = done.saturating_sub(a) as f64 / 60.0;
        if mean <= 0.0 {
            self.shown = None;
            return StepTime::Unknown;
        }
        let left = (total - done) as f64 / mean;
        let bucket = LEFT.iter().position(|l| left < l.0).unwrap_or(LEFT.len() - 1);
        if low > 0 && high as f64 <= low as f64 * 1.6 && self.cap.is_none_or(|cap| bucket <= cap) {
            self.shown = Some(bucket);
            self.cap = Some(bucket);
        } else if self.shown.is_some_and(|i| left > LEFT[i].0 * 2.0) {
            // what was said no longer holds, and a longer time is not said: better none
            self.shown = None;
        }
        self.shown.map_or(StepTime::Unknown, |i| StepTime::Left(LEFT[i].1))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn stages() -> Vec<Stage> {
        STAGES.iter().map(|s| Stage { id: s.id, title: s.title, state: StageState::Pending, done: 0, total: 0, unit: String::new(), rate: None, secs: 0.0, left: 0.0, note: String::new() }).collect()
    }

    #[test]
    fn parts_of_a_step_belong_to_its_stage() {
        for (step, stage) in [("download", "download"), ("extract/system", "unpack"), ("extract/rosetta", "unpack"), ("aot/early", "translate"), ("aot/code", "translate"), ("apfs/volume", "volume"), ("apfs/compress", "volume"), ("esp", "boot")] {
            assert_eq!(stage_of_step(step), Some(stage), "{step}");
        }
        assert_eq!(stage_of_step("something-new"), None);
        assert!(closes_stage("download") && closes_stage("esp") && closes_stage("aot"));
        assert!(!closes_stage("catalog") && !closes_stage("kernel"));
    }

    #[test]
    fn a_guess_exists_before_anything_is_measured() {
        let mut e = Estimator::new(8);
        let mut st = stages();
        let (left, rough, fraction) = e.update(&mut st, 0.0);
        assert!(rough && fraction == 0.0);
        // an 8-thread PC with an SSD: between half an hour and an hour
        assert!((1500.0..3600.0).contains(&left), "{left}");
        assert!(Estimator::typical(2) > Estimator::typical(16));
    }

    #[test]
    fn a_measured_download_replaces_the_guess() {
        let mut e = Estimator::new(8);
        let mut st = stages();
        st[0].state = StageState::Done;
        st[1].state = StageState::Active;
        st[1].total = 10_000_000_000;
        // 50 MB/s for ten seconds
        for t in 0..=10 {
            st[1].done = t * 50_000_000;
            st[1].secs = t as f64;
            e.sample(1, t as f64, st[1].done);
        }
        let (_, rough, _) = e.update(&mut st, 10.0);
        assert!(!rough);
        assert!((st[1].rate.unwrap() - 50e6).abs() < 1e6);
        assert!((st[1].left - 190.0).abs() < 5.0, "{}", st[1].left);
    }

    #[test]
    fn a_download_that_stalls_says_so_and_the_time_never_goes_up() {
        let mut calm = Calm::default();
        let (total, mut done) = (10_000_000_000u64, 0u64);
        let mut seen = vec![];
        // 20 MB/s, then almost nothing, then slower than before, then fast again
        for t in 0..=480u64 {
            done += match t {
                0..=149 => 20_000_000,
                150..=239 => 1_000,
                240..=359 => 5_000_000,
                _ => 20_000_000,
            };
            seen.push((t, calm.see(1, t as f64, done.min(total - 1), total, true)));
        }
        assert!(seen[..59].iter().all(|s| s.1 == StepTime::Unknown), "nothing before a steady minute");
        assert_eq!(seen[100].1, StepTime::Left("about 10 minutes"));
        assert!(seen[190..240].iter().all(|s| s.1 == StepTime::Waiting), "{:?}", &seen[180..200]);
        assert!(seen[320].1 == StepTime::Unknown, "slower now: a longer time is not said: {:?}", seen[320]);
        let said: Vec<usize> = seen.iter().filter_map(|s| match s.1 {
            StepTime::Left(w) => LEFT.iter().position(|l| l.1 == w),
            _ => None,
        }).collect();
        assert!(said.windows(2).all(|p| p[1] <= p[0]), "{said:?}");
        assert!(matches!(seen[480].1, StepTime::Left(_)), "{:?}", seen[480]);
    }

    #[test]
    fn a_download_that_loses_its_last_pieces_is_still_seen_to_wait() {
        let mut calm = Calm::default();
        let total = 10_000_000_000u64;
        for t in 0..60 {
            calm.see(1, t as f64, t * 12_000_000, total, true);
        }
        // nothing moves any more, and after half a minute the broken connections take back what was not whole
        let seen: Vec<StepTime> = (60..100).map(|t| calm.see(1, t as f64, 708_000_000 - if t > 88 { 30_000_000 } else { 0 }, total, true)).collect();
        assert_eq!(seen[35], StepTime::Waiting);
        assert_eq!(seen[39], StepTime::Waiting);
    }

    #[test]
    fn a_slow_disk_stretches_the_later_stages() {
        let mut fast = Estimator::new(8);
        let mut slow = Estimator::new(8);
        fast.finished(2, 200.0);
        slow.finished(2, 1200.0);
        let (mut a, mut b) = (stages(), stages());
        let (all_fast, all_slow) = (fast.update(&mut a, 0.0).0, slow.update(&mut b, 0.0).0);
        assert!(all_slow > all_fast * 1.5, "{all_slow} {all_fast}");
        // the disk-bound stages themselves stretch by what was measured: six times here, capped at five
        let disk = |st: &[Stage]| -> f64 { st.iter().zip(STAGES).filter(|(_, sp)| sp.class == Class::Disk).map(|(s, _)| s.left).sum() };
        assert!(disk(&b) > disk(&a) * 4.0, "{} {}", disk(&b), disk(&a));
    }
}
