// A fixture for `scripts/check-outbound.mjs`: code that builds its own client,
// as the server would have before 66.2. The gate must catch it.
fn client() -> reqwest::Client {
    reqwest::Client::builder().build().expect("http client")
}
