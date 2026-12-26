//! Loops over typed arrays whose rounds can run on several threads at once.
//!
//! The compiler finds `for` loops that only calculate with Numbers and only change elements of
//! typed arrays. Before one starts, the generated code finds out here whether it is large enough
//! to be worth waking other threads, and whether no round uses an element that another one
//! changes. If so, this thread and a few helpers share the rounds, and the loop is over once all
//! are done. No other code of the program runs meanwhile, so it can't tell the difference.
//!
//! No thread is started before the first such loop.

use std::{
    mem,
    num::NonZero,
    ops::{Add, Mul, Sub},
    sync::{
        Condvar, Mutex, PoisonError,
        atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering},
    },
    thread,
};

use crate::{Completion, thread::lock};

/// How much a loop has to do before threads share it, in operations as the compiler counts them.
/// On one thread that takes 0.05 to 0.1 ms, about as long as until threads that sleep have
/// started to help and are done.
const WORTHWHILE: f64 = 400_000.0;

/// How much there has to be for each thread that helps.
const SHARE: f64 = 150_000.0;

/// Replaces [`WORTHWHILE`], so that tests can share small loops too.
const LEAST_VARIABLE: &str = "TRIOXIDE_SHARE_LOOPS_FROM";

/// How many threads help at most.
const MOST_HELPERS: usize = 15;

/// In how many pieces each thread takes its part, as some threads run slower than others.
const PIECES: usize = 8;

/// The largest numbers that places in an array are calculated from here. With [`MOST_ROUNDS`],
/// results are at most 2^53, up to where Numbers are exact.
const LARGEST: i64 = 1 << 52;

/// The largest factor of a loop's variable in such a calculation.
const LARGEST_FACTOR: i64 = 1 << 20;

/// The largest value of a loop's variable.
const MOST_ROUNDS: i64 = 1 << 32;

/// The bits of how much work is worthwhile: 0 before anything has asked.
static LEAST: AtomicU64 = AtomicU64::new(0);

/// Has every loop run on its own thread from now on, for programs that keep all cores busy in
/// other ways.
pub fn use_one_thread() {
    LEAST.store(f64::INFINITY.to_bits(), Ordering::Relaxed);
}

#[inline]
fn least() -> f64 {
    match LEAST.load(Ordering::Relaxed) {
        0 => find_least(),
        bits => f64::from_bits(bits),
    }
}

#[cold]
fn find_least() -> f64 {
    let least = if thread::available_parallelism().map_or(1, NonZero::get) == 1 {
        f64::INFINITY
    } else {
        std::env::var(LEAST_VARIABLE)
            .ok()
            .and_then(|least| least.parse::<f64>().ok())
            .map_or(WORTHWHILE, |least| least.max(1.0))
    };
    // Unless another thread has called `use_one_thread`.
    match LEAST.compare_exchange(0, least.to_bits(), Ordering::Relaxed, Ordering::Relaxed) {
        Ok(_) => least,
        Err(bits) => f64::from_bits(bits),
    }
}

/// The values that a loop's variable has.
#[derive(Debug, Clone, Copy)]
pub struct Rounds {
    first: i64,
    step: i64,
    count: i64,
}

impl Rounds {
    /// Those of `for (let i = first; i + offset < limit; i += step)`, for a positive `step`. None
    /// if there are too many to be sure of anything.
    #[inline]
    pub fn below(first: i64, offset: i64, limit: f64, step: i64) -> Self {
        Self::until(first, limit.ceil(), offset, step)
    }

    /// The same for `<=`.
    #[inline]
    pub fn up_to(first: i64, offset: i64, limit: f64, step: i64) -> Self {
        Self::until(first, limit.floor() + 1.0, offset, step)
    }

    #[inline]
    #[expect(clippy::cast_possible_truncation, reason = "a small integer")]
    #[expect(clippy::cast_precision_loss, reason = "a power of two")]
    fn until(first: i64, limit: f64, offset: i64, step: i64) -> Self {
        let most = MOST_ROUNDS as f64;
        // Not for NaN either.
        let is_small = limit.abs() <= most
            && [first, offset]
                .iter()
                .all(|it| it.unsigned_abs() <= MOST_ROUNDS.unsigned_abs());
        let distance = if is_small {
            limit as i64 - offset - first
        } else {
            0
        };
        Self {
            first,
            step,
            count: (distance.max(0) + step - 1) / step,
        }
    }
}

/// How many rounds a loop inside another one takes, about.
#[inline]
pub fn count_rounds(first: f64, limit: f64, step: f64) -> f64 {
    ((limit - first) / step).max(0.0)
}

/// Where in an array a round of a loop uses an element, from one place to another, in terms of
/// the loop's variable: `factor * variable + from` to `factor * variable + to`.
///
/// Operators calculate with it as JavaScript does with Numbers. It is `None` where that could
/// be inexact or isn't of this form.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Span(Option<Known>);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Known {
    factor: i64,
    from: i64,
    to: i64,
}

impl Span {
    /// The loop's variable itself.
    pub const VARIABLE: Self = Self(Some(Known {
        factor: 1,
        from: 0,
        to: 0,
    }));

    /// What stays the same in all rounds.
    #[expect(clippy::cast_possible_truncation, reason = "checked to be an integer")]
    #[expect(clippy::cast_precision_loss, reason = "a power of two")]
    #[expect(clippy::float_cmp, reason = "integers are equal to their floor")]
    pub fn of(number: f64) -> Self {
        let is_integer = number.floor() == number && number.abs() <= LARGEST as f64;
        let number = number as i64;
        Self::checked(0, Some(number), Some(number)).within(is_integer)
    }

    /// What the variable of a loop inside this one can be, which counts up from `first` while it
    /// is less than `limit`.
    pub fn below(first: Self, limit: Self) -> Self {
        first.until(limit, 1)
    }

    /// The same while it is at most `limit`.
    pub fn up_to(first: Self, limit: Self) -> Self {
        first.until(limit, 0)
    }

    fn until(self, limit: Self, less: i64) -> Self {
        let (Some(first), Some(limit)) = (self.0, limit.0) else {
            return Self(None);
        };
        Self::checked(0, Some(first.from), limit.to.checked_sub(less))
            .within(first.factor == 0 && limit.factor == 0)
    }

    fn within(self, is_known: bool) -> Self {
        Self(self.0.filter(|_| is_known))
    }

    fn checked(factor: i64, from: Option<i64>, to: Option<i64>) -> Self {
        let small = |it: &i64| it.unsigned_abs() <= LARGEST.unsigned_abs();
        let (Some(from), Some(to)) = (from.filter(small), to.filter(small)) else {
            return Self(None);
        };
        Self(Some(Known { factor, from, to }))
            .within(factor.unsigned_abs() <= LARGEST_FACTOR.unsigned_abs())
    }
}

impl Add for Span {
    type Output = Self;

    fn add(self, other: Self) -> Self {
        let (Some(one), Some(other)) = (self.0, other.0) else {
            return Self(None);
        };
        Self::checked(
            one.factor + other.factor,
            one.from.checked_add(other.from),
            one.to.checked_add(other.to),
        )
    }
}

impl Sub for Span {
    type Output = Self;

    fn sub(self, other: Self) -> Self {
        let (Some(one), Some(other)) = (self.0, other.0) else {
            return Self(None);
        };
        Self::checked(
            one.factor - other.factor,
            one.from.checked_sub(other.to),
            one.to.checked_sub(other.from),
        )
    }
}

impl Mul for Span {
    type Output = Self;

    /// One of them has to be the same number in all rounds.
    fn mul(self, other: Self) -> Self {
        let (Some(one), Some(other)) = (self.0, other.0) else {
            return Self(None);
        };
        let is_same = |it: Known| it.factor == 0 && it.from == it.to;
        let (one, by) = match (is_same(one), is_same(other)) {
            (_, true) => (one, other.from),
            (true, _) => (other, one.from),
            _ => return Self(None),
        };
        let (from, to) = if by < 0 {
            (one.to, one.from)
        } else {
            (one.from, one.to)
        };
        match one.factor.checked_mul(by) {
            Some(factor) => Self::checked(factor, from.checked_mul(by), to.checked_mul(by)),
            None => Self(None),
        }
    }
}

impl Rounds {
    /// Whether no round uses a place in an array that another one changes, if those are the
    /// places which they change and only read.
    ///
    /// A loop inside with no rounds uses none, and its span starts after where it ends. That only
    /// ever makes the places looked at here more.
    pub fn are_apart(&self, written: &[Span], read: &[Span]) -> bool {
        let known = |spans: &[Span]| spans.iter().map(|it| it.0).collect::<Option<Vec<_>>>();
        let (Some(written), Some(read)) = (known(written), known(read)) else {
            return false;
        };
        let Some(factor) = written.first().map(|it| it.factor) else {
            return true;
        };
        // What moves along with the places that change has to stay within one step of them.
        let (along, others): (Vec<_>, Vec<_>) = read.iter().partition(|it| it.factor == factor);
        let moving = || written.iter().chain(&along);
        let from = moving().map(|it| it.from).min().unwrap_or(0);
        let to = moving().map(|it| it.to).max().unwrap_or(0);
        // The rest is where no round changes anything.
        let changed = written.iter().map(|it| self.all_places(*it));
        let changed = changed.reduce(|one, other| (one.0.min(other.0), one.1.max(other.1)));
        written.iter().all(|it| it.factor == factor)
            && factor.saturating_mul(self.step).saturating_abs() > to - from
            && others.iter().all(|it| {
                let (first, last) = self.all_places(*it);
                changed.is_some_and(|(from, to)| last < from || to < first)
            })
    }

    /// The first and the last place of all rounds.
    fn all_places(&self, span: Known) -> (i64, i64) {
        let last = self.first + (self.count - 1) * self.step;
        let ends = [self.first * span.factor, last * span.factor];
        let (low, high) = (ends[0].min(ends[1]), ends[0].max(ends[1]));
        // Empty ones aren't on any side of others.
        (low + span.from.min(span.to), high + span.to.max(span.from))
    }
}

/// Runs a loop on several threads if that is worthwhile and possible. Otherwise it returns
/// `false`, and has done nothing.
///
/// `operations` says how many a round takes, and `are_apart` whether no round uses what another
/// one changes. `run` runs the rounds from one value of the variable to another. The compiler
/// makes sure that what it does is only to read numbers that nothing changes, and to use
/// elements of typed arrays that are where `are_apart` says.
#[inline]
#[expect(clippy::cast_precision_loss, reason = "an estimate")]
pub fn share_rounds(
    rounds: Rounds,
    operations: impl FnOnce() -> Completion<f64>,
    are_apart: impl FnOnce(&Rounds) -> Completion<bool>,
    run: impl Fn(i64, i64) -> Completion<()>,
) -> bool {
    if rounds.count < 2 {
        return false;
    }
    // Neither throws, as the typed arrays in them are known.
    let Ok(operations) = operations() else {
        return false;
    };
    let work = operations * rounds.count as f64;
    work >= least() && are_apart(&rounds).is_ok_and(|it| it) && share(rounds, work, &run)
}

/// Rounds that threads take pieces of.
struct Job {
    run: &'static dyn Fn(i64, i64) -> Completion<()>,
    rounds: Rounds,
    piece: i64,
    next: AtomicUsize,
}

// SAFETY: `run` only does what `share_rounds` asks of it, for which it makes no difference on
// which thread that happens.
unsafe impl Sync for Job {}

impl Job {
    /// # Safety
    ///
    /// Nothing uses the job once `run` is gone.
    unsafe fn new(rounds: Rounds, piece: i64, run: &dyn Fn(i64, i64) -> Completion<()>) -> Self {
        // SAFETY: only the lifetime changes, which the caller takes care of.
        let run = unsafe {
            mem::transmute::<
                &dyn Fn(i64, i64) -> Completion<()>,
                &'static dyn Fn(i64, i64) -> Completion<()>,
            >(run)
        };
        Self {
            run,
            rounds,
            piece,
            next: AtomicUsize::new(0),
        }
    }

    /// Takes pieces until there are none.
    fn work(&self) {
        let Rounds { first, step, count } = self.rounds;
        loop {
            let piece = self.next.fetch_add(1, Ordering::Relaxed);
            let from = i64::try_from(piece)
                .unwrap_or(i64::MAX)
                .saturating_mul(self.piece);
            if from >= count {
                return;
            }
            let to = (from + self.piece).min(count);
            let result = (self.run)(first + from * step, first + to * step);
            assert!(result.is_ok(), "known typed arrays have no code to run");
        }
    }
}

/// A job that threads can join, for as long as it is in [`Pool::open`].
#[derive(Clone, Copy)]
struct Open(*const Job);

// SAFETY: a `Job` is `Sync`.
unsafe impl Send for Open {}

struct Pool {
    state: Mutex<State>,
    /// There is a job.
    opened: Condvar,
    /// The last helper is done.
    finished: Condvar,
}

struct State {
    open: Option<Open>,
    /// How many more threads the job is worth.
    wanted: usize,
    /// How many threads help with it.
    helping: usize,
    started: usize,
}

static POOL: Pool = Pool {
    state: Mutex::new(State {
        open: None,
        wanted: 0,
        helping: 0,
        started: 0,
    }),
    opened: Condvar::new(),
    finished: Condvar::new(),
};

/// Whether a thread shares a loop. Another one runs its own alone then.
static IS_BUSY: AtomicBool = AtomicBool::new(false);

#[cold]
#[inline(never)]
#[expect(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "a small positive number"
)]
fn share(rounds: Rounds, work: f64, run: &dyn Fn(i64, i64) -> Completion<()>) -> bool {
    if IS_BUSY.swap(true, Ordering::Acquire) {
        return false;
    }
    let most = thread::available_parallelism()
        .map_or(0, |cores| cores.get() - 1)
        .min(MOST_HELPERS);
    let is_test = least() < WORTHWHILE;
    let helpers = if is_test {
        most
    } else {
        most.min((work / SHARE) as usize)
    };
    let helpers = POOL.start(helpers);
    if helpers > 0 {
        let pieces = i64::try_from((helpers + 1) * PIECES).unwrap_or(1);
        let piece = (rounds.count + pieces - 1) / pieces;
        // SAFETY: `Pool::run` waits until all threads are done.
        let job = unsafe { Job::new(rounds, piece, run) };
        POOL.run(&job, helpers);
    }
    IS_BUSY.store(false, Ordering::Release);
    helpers > 0
}

impl Pool {
    /// Starts threads until there are this many, and returns how many of those there are.
    fn start(&'static self, count: usize) -> usize {
        let mut state = lock(&self.state);
        while state.started < count {
            let helper = thread::Builder::new()
                .name("loops".to_owned())
                .spawn(|| self.help());
            if helper.is_err() {
                break;
            }
            state.started += 1;
        }
        state.started.min(count)
    }

    /// Does a job together with so many helpers, unless it is done before they are awake.
    fn run(&self, job: &Job, helpers: usize) {
        {
            let mut state = lock(&self.state);
            state.open = Some(Open(job));
            state.wanted = helpers;
        }
        for _ in 0..helpers {
            self.opened.notify_one();
        }
        job.work();
        let mut state = lock(&self.state);
        state.open = None;
        while state.helping > 0 {
            state = self
                .finished
                .wait(state)
                .unwrap_or_else(PoisonError::into_inner);
        }
    }

    /// What a helper does until the program ends.
    fn help(&self) {
        let mut state = lock(&self.state);
        loop {
            match state.open.filter(|_| state.wanted > 0) {
                Some(Open(job)) => {
                    state.wanted -= 1;
                    state.helping += 1;
                    drop(state);
                    // SAFETY: `run` waits for this thread, which counts as helping.
                    unsafe { &*job }.work();
                    state = lock(&self.state);
                    state.helping -= 1;
                    if state.helping == 0 {
                        self.finished.notify_one();
                    }
                }
                None => {
                    state = self
                        .opened
                        .wait(state)
                        .unwrap_or_else(PoisonError::into_inner);
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use std::cell::Cell;

    use super::{Job, POOL, Rounds, Span};

    /// Which rounds a loop has, by running it.
    fn slowly(first: i64, offset: i64, limit: f64, step: i64, or_equal: bool) -> i64 {
        let mut count = 0;
        let mut i = first;
        #[expect(clippy::cast_precision_loss, reason = "small")]
        while ((i + offset) as f64) < limit || or_equal && (i + offset) as f64 <= limit {
            count += 1;
            i += step;
        }
        count
    }

    #[test]
    fn counts_the_rounds_of_a_loop() {
        for first in [-3, 0, 2] {
            for offset in [-1, 0, 3] {
                for limit in [-7.0, 0.0, 0.5, 6.0, 6.5, 7.0, f64::NAN] {
                    for step in [1, 2, 4] {
                        let below = Rounds::below(first, offset, limit, step);
                        assert_eq!(below.count, slowly(first, offset, limit, step, false));
                        let up_to = Rounds::up_to(first, offset, limit, step);
                        assert_eq!(up_to.count, slowly(first, offset, limit, step, true));
                    }
                }
            }
        }
        assert_eq!(Rounds::below(0, 0, f64::INFINITY, 1).count, 0);
    }

    #[test]
    fn finds_rounds_that_use_the_same_place() {
        let of = Span::of;
        let y = Span::VARIABLE;
        let x = Span::below(of(0.0), of(10.0));
        let rows = Rounds::below(0, 0, 10.0, 1);
        assert!(rows.are_apart(&[y * of(10.0) + x], &[]));
        assert!(rows.are_apart(&[(of(10.0) * y + x) * of(4.0) + of(3.0)], &[]));
        assert!(rows.are_apart(&[of(0.0) - y * of(10.0) - x], &[]));
        // The rows overlap, or one round reads what the next one writes.
        assert!(!rows.are_apart(&[y * of(9.0) + x], &[]));
        assert!(!rows.are_apart(&[y * of(10.0) + Span::up_to(of(0.0), of(10.0))], &[]));
        assert!(!rows.are_apart(&[y, y - of(1.0)], &[]));
        assert!(!rows.are_apart(&[y, y * of(2.0)], &[]));
        assert!(!rows.are_apart(&[x], &[]));
        assert!(!rows.are_apart(&[y * y], &[]));
        assert!(!rows.are_apart(&[y + of(0.5)], &[]));
        assert!(!rows.are_apart(&[y * of(1e300)], &[]));
        let pixels = Rounds::below(0, 3, 40.0, 4);
        assert!(pixels.are_apart(&[y, y + of(1.0), y + of(2.0), y + of(3.0)], &[]));
        assert!(!pixels.are_apart(&[y, y + of(4.0)], &[]));
        assert!(!pixels.are_apart(&[y], &[y + of(4.0)]));
        assert!(pixels.are_apart(&[y], &[y + of(3.0)]));
        // Elimination: every row below the third one changes by that one.
        let below = Rounds::below(4, 0, 10.0, 1);
        let third = of(3.0) * of(10.0) + x;
        assert!(below.are_apart(&[y * of(10.0) + x], &[y * of(10.0) + of(3.0), third]));
        assert!(!rows.are_apart(&[y * of(10.0) + x], &[third]));
    }

    #[test]
    fn runs_every_round_once() {
        struct Counts(Vec<Cell<u32>>);
        // SAFETY: each round has a cell of its own.
        unsafe impl Sync for Counts {}

        let counts = Counts(vec![Cell::new(0); 1000]);
        let run = |from: i64, to: i64| {
            for i in from..to {
                let count = &counts.0[usize::try_from(i).expect("positive")];
                count.set(count.get() + 1);
            }
            Ok(())
        };
        let rounds = Rounds::below(0, 0, 1000.0, 1);
        for _ in 0..200 {
            let helpers = POOL.start(3);
            // SAFETY: `Pool::run` waits until all threads are done.
            let job = unsafe { Job::new(rounds, 7, &run) };
            POOL.run(&job, helpers);
        }
        assert!(counts.0.iter().all(|it| it.get() == 200));
    }
}
