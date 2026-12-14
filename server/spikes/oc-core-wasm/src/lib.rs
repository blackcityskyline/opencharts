//! Throwaway harness for the 56.12 spike: oc-core's indicator accelerators
//! behind a C ABI, so the same code can be timed natively and in a browser via
//! `WebAssembly.instantiate`. Not part of the product.

use std::alloc::{alloc, dealloc, Layout};

use oc_core::{
    indicators::{compute, Indicator, Params},
    stats::Bar,
};

#[no_mangle]
pub extern "C" fn alloc_bytes(len: usize) -> *mut u8 {
    if len == 0 {
        return std::ptr::null_mut();
    }
    unsafe { alloc(Layout::from_size_align(len, 8).unwrap()) }
}

#[no_mangle]
pub extern "C" fn free_bytes(ptr: *mut u8, len: usize) {
    if ptr.is_null() || len == 0 {
        return;
    }
    unsafe { dealloc(ptr, Layout::from_size_align(len, 8).unwrap()) }
}

fn kind_of(kind: u32) -> Indicator {
    match kind {
        0 => Indicator::Sma,
        1 => Indicator::Ema,
        2 => Indicator::Rsi,
        3 => Indicator::Atr,
        4 => Indicator::Macd,
        5 => Indicator::Bollinger,
        6 => Indicator::Stochastic,
        _ => Indicator::Vwap,
    }
}

/// `bars` is 6 f64 per bar (time, o, h, l, c, v); `out` receives the first
/// output column, one f64 per bar. Returns the number of columns computed.
#[no_mangle]
pub extern "C" fn indicator(kind: u32, bars: *const f64, n: usize, out: *mut f64) -> usize {
    let raw = unsafe { std::slice::from_raw_parts(bars, n * 6) };
    let bars: Vec<Bar> = raw
        .chunks_exact(6)
        .map(|b| Bar {
            time: b[0] as i64,
            open: b[1],
            high: b[2],
            low: b[3],
            close: b[4],
            volume: b[5],
        })
        .collect();
    let columns = compute(kind_of(kind), &bars, Params::default());
    let first = &columns[0];
    unsafe {
        std::ptr::copy_nonoverlapping(first.as_ptr(), out, n);
    }
    columns.len()
}
