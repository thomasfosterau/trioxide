//! `native:usage`: the time and memory the program takes.

use trioxide_ecma::{self as js, Call, Completion, Value};

fn list(values: impl IntoIterator<Item = f64>) -> Value {
    js::create_array_from_list(values.into_iter().map(Value::from)).into()
}

/// `resources()`: what the process has used, in the order of `process.resourceUsage()`.
pub fn resources(_: &Call<'_>) -> Completion {
    Ok(list(system::resources()))
}

/// `thread_time()`: the microseconds this thread ran, in the program and in the system.
pub fn thread_time(_: &Call<'_>) -> Completion {
    Ok(list(system::thread_time()))
}

/// `resident()`: the bytes of memory the process has.
pub fn resident(_: &Call<'_>) -> Completion {
    Ok(system::resident().into())
}

/// `heap()`: the bytes this thread has for objects, and those they take.
pub fn heap(_: &Call<'_>) -> Completion {
    Ok(list(heap_bytes()))
}

/// What [`heap`] returns.
#[expect(clippy::cast_precision_loss, reason = "no memory is that large")]
pub(crate) fn heap_bytes() -> [f64; 2] {
    let usage = js::memory_usage();
    [usage.total as f64, usage.used as f64]
}

/// `limits()`: how much memory the process may use, or infinity, and how much it could still get.
pub fn limits(_: &Call<'_>) -> Completion {
    Ok(list(memory_limits()))
}

/// What [`limits`] returns.
pub(crate) fn memory_limits() -> [f64; 2] {
    system::limits()
}

#[cfg(unix)]
mod system {
    use std::fs::read_to_string;

    use nix::sys::{
        resource::{Usage, UsageWho, getrusage},
        time::{TimeVal, TimeValLike},
    };

    #[expect(clippy::cast_precision_loss, reason = "no program takes that much")]
    fn microseconds(time: TimeVal) -> f64 {
        time.num_microseconds() as f64
    }

    #[expect(clippy::cast_precision_loss, reason = "no program takes that much")]
    pub fn resources() -> [f64; 16] {
        let Ok(usage) = getrusage(UsageWho::RUSAGE_SELF) else {
            return [0.0; 16];
        };
        // Apple counts in bytes, and the others in kilobytes.
        let unit = if cfg!(target_vendor = "apple") {
            1024
        } else {
            1
        };
        let counts = [
            usage.max_rss() / unit,
            usage.shared_integral(),
            usage.unshared_data_integral(),
            usage.unshared_stack_integral(),
            usage.minor_page_faults(),
            usage.major_page_faults(),
            usage.full_swaps(),
            usage.block_reads(),
            usage.block_writes(),
            usage.ipc_sends(),
            usage.ipc_receives(),
            usage.signals(),
            usage.voluntary_context_switches(),
            usage.involuntary_context_switches(),
        ];
        let mut all = [0.0; 16];
        all[..2].copy_from_slice(&times(&usage));
        for (value, count) in all[2..].iter_mut().zip(counts) {
            *value = count as f64;
        }
        all
    }

    fn times(usage: &Usage) -> [f64; 2] {
        [usage.user_time(), usage.system_time()].map(microseconds)
    }

    pub fn thread_time() -> [f64; 2] {
        #[cfg(any(target_os = "linux", target_os = "freebsd", target_os = "openbsd"))]
        let who = UsageWho::RUSAGE_THREAD;
        #[cfg(not(any(target_os = "linux", target_os = "freebsd", target_os = "openbsd")))]
        let who = UsageWho::RUSAGE_SELF;
        getrusage(who).map_or([0.0; 2], |usage| times(&usage))
    }

    /// The first number of a line of `/proc` or `/sys`.
    fn number(text: &str) -> Option<f64> {
        text.split_ascii_whitespace().next()?.parse().ok()
    }

    pub fn resident() -> f64 {
        #[expect(clippy::cast_precision_loss, reason = "pages are small")]
        let page = rustix::param::page_size() as f64;
        let pages = read_to_string("/proc/self/statm").ok();
        let pages = pages.and_then(|text| number(text.split_once(' ')?.1));
        // Without `/proc`, the most that it ever was.
        pages.map_or_else(|| resources()[2] * 1024.0, |pages| pages * page)
    }

    /// The limits that Linux sets for groups of processes, and what this one's group uses.
    fn group() -> Option<(f64, f64)> {
        let groups = read_to_string("/proc/self/cgroup").ok()?;
        let first = groups.lines().find_map(|line| {
            let (names, path) = line.split_once(':')?.1.split_once(':')?;
            names
                .split(',')
                .any(|name| name == "memory")
                .then_some(path)
        });
        let read = |path: &str| read_to_string(path).ok().and_then(|text| number(&text));
        if let Some(path) = first {
            let read = |name: &str| {
                read(&format!("/sys/fs/cgroup/memory{path}/{name}"))
                    .or_else(|| read(&format!("/sys/fs/cgroup/memory/{name}")))
            };
            let most = read("memory.limit_in_bytes")?;
            let soft = read("memory.soft_limit_in_bytes").unwrap_or(f64::INFINITY);
            // What it says when there is none.
            let limit = Some(most.min(soft)).filter(|limit| *limit < 9e18);
            return Some((
                limit.unwrap_or(f64::INFINITY),
                read("memory.usage_in_bytes").unwrap_or(0.0),
            ));
        }
        let own = groups.lines().find_map(|line| line.strip_prefix("0::"))?;
        let mut limit = f64::INFINITY;
        // The groups that this one is in have limits, too.
        let mut path = own.trim_end_matches('/');
        loop {
            for name in ["memory.max", "memory.high"] {
                let own = read(&format!("/sys/fs/cgroup{path}/{name}"));
                limit = limit.min(own.unwrap_or(f64::INFINITY));
            }
            let Some((parent, _)) = path.rsplit_once('/') else {
                break;
            };
            path = parent;
        }
        let used = read(&format!("/sys/fs/cgroup{own}/memory.current"));
        Some((limit, used.unwrap_or(0.0)))
    }

    pub fn limits() -> [f64; 2] {
        let info = read_to_string("/proc/meminfo").unwrap_or_default();
        let [total, free] = ["MemTotal:", "MemAvailable:"].map(|name| {
            let line = info.lines().find_map(|line| line.strip_prefix(name));
            line.and_then(number).unwrap_or(0.0) * 1024.0
        });
        match group() {
            Some((limit, used)) if limit <= total => [limit, (limit - used).max(0.0)],
            Some((limit, _)) => [limit, free],
            None => [0.0, free],
        }
    }
}

#[cfg(not(unix))]
mod system {
    pub const fn resources() -> [f64; 16] {
        [0.0; 16]
    }

    pub const fn thread_time() -> [f64; 2] {
        [0.0; 2]
    }

    #[expect(clippy::cast_precision_loss, reason = "no memory is that large")]
    pub fn resident() -> f64 {
        trioxide_ecma::memory_usage().total as f64
    }

    pub const fn limits() -> [f64; 2] {
        [0.0; 2]
    }
}
