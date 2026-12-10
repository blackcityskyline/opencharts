//! Throwaway: does one Binance stream survive, and which frames arrive?
//!
//! Prints one line per event with the seconds since connect: text count, ping,
//! pong, and the socket error. Run for `PROBE_SECS` (default 300).

use std::time::{Duration, Instant};

use futures_util::StreamExt;
use tokio_tungstenite::connect_async;
use tokio_tungstenite::tungstenite::Message;

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let url = std::env::args()
        .nth(1)
        .unwrap_or_else(|| "wss://fstream.binance.com/stream?streams=btcusdt@bookTicker/ethusdt@bookTicker/solusdt@bookTicker".to_owned());
    let secs: u64 = std::env::args()
        .nth(2)
        .and_then(|value| value.parse().ok())
        .unwrap_or(300);
    let (mut socket, _) = connect_async(&url).await?;
    let opened = Instant::now();
    println!("connected {url}");
    let mut texts = 0u64;
    let deadline = tokio::time::sleep(Duration::from_secs(secs));
    tokio::pin!(deadline);
    loop {
        tokio::select! {
            _ = &mut deadline => {
                println!("{:.0}s alive, {texts} text frames", opened.elapsed().as_secs_f64());
                let _ = socket.close(None).await;
                return Ok(());
            }
            message = socket.next() => match message {
                Some(Ok(Message::Text(text))) => {
                    texts += 1;
                    if texts <= 3 || texts % 1000 == 0 {
                        println!("{:.1}s text {texts}: {}", opened.elapsed().as_secs_f64(), &text[..text.len().min(90)]);
                    }
                }
                Some(Ok(Message::Ping(payload))) => {
                    println!("{:.1}s PING {} bytes", opened.elapsed().as_secs_f64(), payload.len());
                }
                Some(Ok(Message::Pong(_))) => {
                    println!("{:.1}s pong", opened.elapsed().as_secs_f64());
                }
                Some(Ok(Message::Close(frame))) => {
                    println!("{:.1}s CLOSE {frame:?} after {texts} texts", opened.elapsed().as_secs_f64());
                    return Ok(());
                }
                Some(Ok(other)) => {
                    println!("{:.1}s other {other:?}", opened.elapsed().as_secs_f64());
                }
                Some(Err(error)) => {
                    println!("{:.1}s ERROR {error} after {texts} texts", opened.elapsed().as_secs_f64());
                    return Err(error.into());
                }
                None => {
                    println!("{:.1}s stream ended after {texts} texts", opened.elapsed().as_secs_f64());
                    return Ok(());
                }
            },
        }
    }
}
