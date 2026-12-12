//! Fetches one image the way the reader does, for testing a proxy:
//!
//!     cargo run -p yoji-fetch --example get -- <url> [proxy]
//!     cargo run -p yoji-fetch --example get -- exit [proxy]   (shows the exit address)
//!
//! The cache uses a fresh temporary directory, so the image is always fetched.

#[tokio::main(flavor = "current_thread")]
async fn main() {
    let mut args = std::env::args().skip(1);
    let url = args.next().expect("an image address");
    let proxy = args.next().map(|p| yoji_fetch::proxy_url(&p).expect("a proxy"));
    let cache = std::env::temp_dir().join(format!("yoji-fetch-get-{}", std::process::id()));
    let fetcher = yoji_fetch::Fetcher::new(proxy.as_deref(), cache.clone()).expect("a fetcher");
    let start = std::time::Instant::now();
    if url == "exit" {
        let ip = fetcher.exit_ip().await.map(|ip| ip.to_string());
        let shown = ip.map(|ip| format!("…{}", &ip[ip.rfind(['.', ':']).unwrap_or(0)..]));
        println!("exit {shown:?} in {:?} via {}", start.elapsed(), proxy.as_deref().unwrap_or("direct"));
        let _ = std::fs::remove_dir_all(cache);
        return;
    }
    match fetcher.get(&url).await {
        Ok(image) => println!(
            "{} {} bytes in {:?} via {}",
            image.mime,
            image.bytes.len(),
            start.elapsed(),
            proxy.as_deref().unwrap_or("direct")
        ),
        Err(e) => println!("refused: {e} (via {})", proxy.as_deref().unwrap_or("direct")),
    }
    let _ = std::fs::remove_dir_all(cache);
}
