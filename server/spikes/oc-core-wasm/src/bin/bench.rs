//! Native side of the 56.12 measurement: 100 000 bars, every accelerated
//! indicator, best of five runs.

use std::time::Instant;

use oc_core::{
    indicators::{compute, Indicator, Params},
    stats::Bar,
};

fn bars(n: usize) -> Vec<Bar> {
    let mut price = 1.1_f64;
    (0..n)
        .map(|i| {
            price += ((i as f64) * 0.7).sin() * 0.0002;
            Bar {
                time: 1_700_000_000 + i as i64 * 60,
                open: price,
                high: price + 0.0003,
                low: price - 0.0003,
                close: price,
                volume: 10.0,
            }
        })
        .collect()
}

fn main() {
    const N: usize = 100_000;
    let bars = bars(N);
    for kind in [
        Indicator::Sma,
        Indicator::Ema,
        Indicator::Rsi,
        Indicator::Atr,
        Indicator::Macd,
        Indicator::Bollinger,
        Indicator::Stochastic,
        Indicator::Vwap,
    ] {
        let mut best = f64::MAX;
        for _ in 0..5 {
            let started = Instant::now();
            let columns = compute(kind, &bars, Params::default());
            let elapsed = started.elapsed().as_secs_f64() * 1000.0;
            std::hint::black_box(columns);
            best = best.min(elapsed);
        }
        println!("{kind:?} {best:.3} ms");
    }
}
