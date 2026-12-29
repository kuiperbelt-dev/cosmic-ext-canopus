use std::time::Duration;

use backups_plan::Left;

/// Large files, then many small ones, with no change of speed: each byte takes 10 ns and each file 4 ms. Returns what
/// is said every two seconds, with the true time left then.
fn run(left: &mut Left, parts: [(u64, u64); 2]) -> Vec<(Option<u64>, f64)> {
    let cost = |bytes: u64, files: u64| bytes as f64 * 1e-8 + files as f64 * 0.004;
    let whole: f64 = parts.iter().map(|p| cost(p.0, p.1)).sum();
    let (mut said, mut now, mut before, mut done) = (Vec::new(), 0.0, 0.0, (0, 0));
    for (bytes, files) in parts {
        let lasts = cost(bytes, files);
        while now < before + lasts {
            let part = (now - before) / lasts;
            let read = done.0 + (bytes as f64 * part) as u64;
            let seen = done.1 + (files as f64 * part) as u64;
            let shown = left.after(Duration::from_secs_f64(now), read, seen);
            said.push((shown.map(|d| d.as_secs()), whole - now));
            now += 2.0;
        }
        before += lasts;
        done = (done.0 + bytes, done.1 + files);
    }
    said
}

/// 200 GB in 2,000 files take 33 minutes, then 20 GB in a million files 70 minutes.
#[test]
fn small_files_after_large_ones_are_not_told_by_the_pace_of_the_large() {
    let mut left = Left::new(220_000_000_000, 1_002_000);
    let said = run(
        &mut left,
        [(200_000_000_000, 2_000), (20_000_000_000, 1_000_000)],
    );
    // Nothing for the first minute and a half, and then a time.
    assert!(said.iter().take(45).all(|s| s.0.is_none()));
    let shown: Vec<(u64, f64)> = said.iter().filter_map(|s| Some((s.0?, s.1))).collect();
    // By the bytes alone nine tenths would be done after the large files, and 4 minutes left of 70. Past the point
    // where small files show, the time is within a factor of 1.5.
    for (shown, truth) in shown.iter().filter(|s| (600.0..3900.0).contains(&s.1)) {
        let off = *shown as f64 / truth;
        assert!((0.66..1.5).contains(&off), "said {shown}, {truth} to go");
    }
    let rose = shown.windows(2).filter(|w| w[1].0 > w[0].0).count();
    assert!(rose <= 2, "rose {rose} times");
}
