//! Renders every message in a local mbox and checks the output for anything
//! that could reach the network or run code. It reads a local corpus only
//! and writes nothing next to it.
//!
//!     cargo run --release -p yoji-render --example corpus -- <mbox>

use std::time::{Duration, Instant};

fn split_mbox(data: &[u8]) -> Vec<&[u8]> {
    let is_envelope = |line: &[u8]| {
        line.starts_with(b"From - ")
            || (line.starts_with(b"From ")
                && [b"Mon ", b"Tue ", b"Wed ", b"Thu ", b"Fri ", b"Sat ", b"Sun "]
                    .iter()
                    .any(|d| line.windows(4).any(|w| w == *d)))
    };
    let mut starts = Vec::new();
    let mut at = 0;
    for line in data.split_inclusive(|&b| b == b'\n') {
        if is_envelope(line) {
            starts.push(at);
        }
        at += line.len();
    }
    starts.push(data.len());
    starts
        .windows(2)
        .map(|w| {
            let msg = &data[w[0]..w[1]];
            msg.iter().position(|&b| b == b'\n').map_or(msg, |p| &msg[p + 1..])
        })
        .filter(|m| !m.is_empty())
        .collect()
}

fn main() {
    let path = std::env::args().nth(1).expect("usage: corpus <mbox>");
    let data = std::fs::read(&path).expect("read mbox");
    let messages = split_mbox(&data);
    let (mut html, mut text, mut blocked, mut with_blocked) = (0, 0, 0, 0);
    let mut slowest = (Duration::ZERO, 0);
    let mut total = Duration::ZERO;
    let mut problems = Vec::new();
    for (i, raw) in messages.iter().enumerate() {
        let start = Instant::now();
        let r = yoji_render::render(raw, yoji_render::Options::default());
        let took = start.elapsed();
        total += took;
        if took > slowest.0 {
            slowest = (took, i);
        }
        if r.from_text {
            text += 1
        } else {
            html += 1
        }
        blocked += r.remote.len();
        with_blocked += usize::from(!r.remote.is_empty());
        // Text is escaped, so every '<' starts a tag. Only tags can do harm.
        let lower = r.html.to_ascii_lowercase();
        let tags: Vec<&str> = lower.split('<').skip(1).map(|t| t.split('>').next().unwrap_or(t)).collect();
        for tag in tags {
            let name: String = tag.chars().take_while(|c| c.is_ascii_alphanumeric() || *c == '/').collect();
            let name = name.trim_start_matches('/');
            if [
                "script", "iframe", "object", "embed", "form", "meta", "link", "base", "style", "svg", "input",
                "video", "audio", "frame",
            ]
            .contains(&name)
            {
                problems.push(format!("#{i}: <{name}>"));
            }
            let attrs = &tag[name.len().min(tag.len())..];
            if attrs.contains("javascript:") || attrs.contains("url(") || attrs.contains("expression(") {
                problems.push(format!("#{i}: <{name}{}>", &attrs[..attrs.len().min(80)]));
            }
            for (at, _) in attrs.match_indices(" on") {
                let rest = &attrs[at + 3..];
                let n: String = rest.chars().take_while(|c| c.is_ascii_alphabetic()).collect();
                if !n.is_empty() && rest[n.len()..].starts_with('=') {
                    problems.push(format!("#{i}: handler on{n}"));
                }
            }
            for src in attrs.match_indices("src=\"").map(|(at, _)| &attrs[at + 5..]) {
                if !src.starts_with("data:image/") {
                    problems.push(format!("#{i}: src={}", &src[..src.len().min(40)]));
                }
            }
            for href in attrs.match_indices("href=\"").map(|(at, _)| &attrs[at + 6..]) {
                if !(href.starts_with("http://") || href.starts_with("https://") || href.starts_with("mailto:")) {
                    problems.push(format!("#{i}: href={}", &href[..href.len().min(40)]));
                }
            }
        }
    }
    println!("{} messages: {html} html, {text} text", messages.len());
    println!("remote images blocked: {blocked} in {with_blocked} messages");
    println!("render time: total {total:?}, slowest {:?} (#{})", slowest.0, slowest.1);
    println!("problems: {}", problems.len());
    for p in problems.iter().take(30) {
        println!("  {p}");
    }
}
