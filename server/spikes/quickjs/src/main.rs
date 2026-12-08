//! QuickJS spike (docs/ROADMAP.md 30.11) — numbers for docs/spikes/quickjs.md.
//!
//! Runs the terminal's own SDK runtime bundle in QuickJS on the 2 000-bar
//! fixture, then exercises the two safety knobs a 24/7 server would need:
//! a memory limit and an interrupt handler.
//!
//! Not part of the ocd workspace and never shipped: `build.sh` bundles the
//! runtime, `cargo run --release` prints the numbers.

use std::time::{Duration, Instant};

use rquickjs::{CatchResultExt, Context, Function, Runtime};

const BUNDLE: &str = include_str!("../bundle.js");
const FIXTURE: &str = include_str!("../../../fixtures/sdk/btcusdt-5m.json");
const EMA_CROSS: &str = include_str!("../../../../examples/sdk/ema-cross.js");

const MEMORY_LIMIT: usize = 64 * 1024 * 1024;
const RUNS: usize = 20;

fn kb(bytes: usize) -> f64 {
    (bytes as f64) / 1024.0
}

fn now_ms(start: Instant) -> f64 {
    start.elapsed().as_secs_f64() * 1000.0
}

fn median(values: &[f64]) -> f64 {
    let mut sorted = values.to_vec();
    sorted.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
    sorted[sorted.len() / 2]
}

fn main() {
    let binary = std::env::current_exe()
        .ok()
        .and_then(|path| std::fs::metadata(path).ok())
        .map(|meta| meta.len())
        .unwrap_or(0);

    let runtime = Runtime::new().expect("a QuickJS runtime");
    runtime.set_memory_limit(MEMORY_LIMIT);
    runtime.set_max_stack_size(512 * 1024);
    let context = Context::full(&runtime).expect("a QuickJS context");

    // Phase 1: load the bundle, then time ema-cross on the fixture.
    let (load_ms, samples, plots) = context.with(|ctx| {
        let load = Instant::now();
        ctx.eval::<(), _>(BUNDLE).expect("the runtime bundle evaluates");
        let load_ms = now_ms(load);

        let spike: rquickjs::Object = ctx.globals().get("__spike").expect("__spike");
        let run: Function = spike.get("run").expect("run");
        let count: Function = spike.get("plots").expect("plots");

        // Warm-up, then the measured runs: ema-cross is the reference script
        // from docs/INDICATOR_SDK.md.
        let first: String = run
            .call((EMA_CROSS, FIXTURE, "{}"))
            .expect("the script runs");
        assert!(first.contains("\"ok\":true"), "ema-cross failed: {first}");

        let mut samples = Vec::with_capacity(RUNS);
        for _ in 0..RUNS {
            let start = Instant::now();
            let reply: String = run
                .call((EMA_CROSS, FIXTURE, "{}"))
                .expect("the script runs");
            samples.push(now_ms(start));
            assert!(reply.contains("\"ok\":true"), "ema-cross failed");
        }
        let plots: usize = count.call((EMA_CROSS, FIXTURE)).expect("plot count");
        (load_ms, samples, plots)
    });

    // Phase 2: a runaway allocation must die at the memory limit.
    runtime.set_memory_limit(8 * 1024 * 1024);
    let memory_error = context
        .with(|ctx| {
            let error = ctx
                .eval::<(), _>("let a = []; for (;;) a.push(new Array(1 << 20).fill(1));")
                .catch(&ctx);
            match error {
                Err(error) => error.to_string().trim().to_string(),
                Ok(()) => "no error".to_string(),
            }
        })
        .trim()
        .to_string();
    runtime.set_memory_limit(MEMORY_LIMIT);

    // Phase 3: a pure CPU loop must die at the interrupt deadline.
    let deadline = Instant::now() + Duration::from_millis(100);
    runtime.set_interrupt_handler(Some(Box::new(move || Instant::now() >= deadline)));
    let (interrupted_ms, stopped) = context.with(|ctx| {
        let start = Instant::now();
        let result = ctx.eval::<(), _>("while (true) {}");
        (now_ms(start), result.is_err())
    });
    runtime.set_interrupt_handler(None);
    assert!(stopped, "the interrupt handler did not stop the loop");

    println!("bundle_kb: {:.1}", kb(BUNDLE.len()));
    println!("binary_kb: {:.1}", kb(binary as usize));
    println!("bundle_load_ms: {load_ms:.2}");
    println!(
        "ema_cross_min_ms: {:.2}",
        samples.iter().copied().fold(f64::MAX, f64::min)
    );
    println!("ema_cross_median_ms: {:.2}", median(&samples));
    println!(
        "ema_cross_max_ms: {:.2}",
        samples.iter().copied().fold(0.0, f64::max)
    );
    println!("ema_cross_runs: {RUNS}");
    println!("plots: {plots}");
    println!("memory_limit_bytes: {MEMORY_LIMIT}");
    println!("memory_limit_error: {memory_error}");
    println!("interrupt_after_ms: {interrupted_ms:.2}");
}
