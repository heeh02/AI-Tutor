use std::time::{Duration, Instant};

fn observe(label: &str, base: Instant, candidate: Instant) {
    let forward = candidate.checked_duration_since(base).map(|d| d.as_nanos());
    let reverse = base.checked_duration_since(candidate).map(|d| d.as_nanos());
    println!("{label}: strictly_later={} equal={} forward_ns={forward:?} reverse_ns={reverse:?}", candidate > base, candidate == base);
}

fn first_reverse_none(base: Instant) -> Option<u64> {
    let returns_none = |ns| base.checked_duration_since(base + Duration::from_nanos(ns)).is_none();
    let (mut low, mut high) = (1, 1_000_000_000);
    if !returns_none(high) { return None; }
    while low < high {
        let middle = low + (high - low) / 2;
        if returns_none(middle) { high = middle; } else { low = middle + 1; }
    }
    Some(low)
}

#[cfg(windows)]
fn qpc_frequency() -> u64 {
    #[link(name = "kernel32")]
    unsafe extern "system" { fn QueryPerformanceFrequency(frequency: *mut i64) -> i32; }
    let mut frequency = 0_i64;
    // Windows writes one LARGE_INTEGER to the valid, aligned output pointer.
    let ok = unsafe { QueryPerformanceFrequency(&mut frequency) };
    assert!(ok != 0 && frequency > 0);
    frequency as u64
}

fn claim_age(now: Instant, captured: Instant, strict_order: bool) -> &'static str {
    if strict_order && captured > now { return "future"; }
    match now.checked_duration_since(captured) {
        None => "future",
        Some(age) if age > Duration::from_millis(250) => "stale",
        Some(_) => "accepted",
    }
}

fn main() {
    let now = Instant::now();
    let step = Duration::from_nanos(1);
    let limit = now + Duration::from_millis(250);
    let future = now + step;
    println!("target={} {}", std::env::consts::OS, std::env::consts::ARCH);
    observe("now_to_now", now, now);
    observe("now_plus_1ns", now, future);
    observe("limit_plus_1ns_vs_limit", limit, limit + step);
    observe("limit_plus_1ns_vs_now", now, limit + step);
    let first = first_reverse_none(now).expect("no reverse rejection within one second");
    println!("first_reverse_none_ns={first}");
    observe("previous_reverse_boundary", now, now + Duration::from_nanos(first - 1));
    observe("first_reverse_none", now, now + Duration::from_nanos(first));
    #[cfg(windows)] {
        let hz = qpc_frequency();
        let epsilon = 1_000_000_000 / hz;
        println!("qpc_frequency_hz={hz} qpc_epsilon_ns={epsilon}");
        assert_eq!(first, epsilon + 1);
    }
    for (label, at, captured, strict) in [("equal", now, now, "accepted"), ("future_1ns", now, future, "future"),
        ("freshness_250ms", limit, now, "accepted"), ("stale_250ms_plus_1ns", limit + step, now, "stale")] {
        let original = claim_age(at, captured, false);
        let explicit = claim_age(at, captured, true);
        println!("{label}: original={original} explicit_order={explicit}");
        assert_eq!(explicit, strict);
    }
    assert!(future > now && limit + step > limit);
}
