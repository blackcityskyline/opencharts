// The second fixture: a dial written as a call, not as a `tokio_tungstenite::`
// path, which the first pattern alone would miss.
async fn connect(url: &str) -> Result<(), Box<dyn std::error::Error>> {
    let (_socket, _answer) = connect_async(url).await?;
    Ok(())
}
