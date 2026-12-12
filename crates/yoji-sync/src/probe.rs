//! Checks whether the server tells a session that has the inbox selected
//! about new mail when it sends NOOP. 163 has no IDLE. If NOOP reports
//! EXISTS, one idle connection can watch the inbox cheaply instead of
//! polling it.
//!
//! The probe uses two connections. One selects INBOX and sends NOOP once a
//! second. The other appends a test message (already \Seen, so it gets no
//! card), flags it, then deletes it. The report says what the watcher saw.

use std::time::{Duration, Instant};

use yoji_imap::{Session, Untagged};

use crate::account::{Stream, open};
use crate::{Secret, Server};

async fn login(server: &Server, user: &str, secret: &Secret) -> yoji_imap::Result<Session<Stream>> {
    open(server, user, secret, Duration::from_secs(30)).await
}

fn describe(untagged: &[Untagged]) -> String {
    if untagged.is_empty() {
        return "（什么都没报）".into();
    }
    untagged
        .iter()
        .map(|u| match u {
            Untagged::Exists(n) => format!("{n} EXISTS"),
            Untagged::Recent(n) => format!("{n} RECENT"),
            Untagged::Expunge(n) => format!("{n} EXPUNGE"),
            Untagged::Fetch(f) => format!("{} FETCH UID {:?} FLAGS {:?}", f.seq, f.uid, f.flags),
            Untagged::Status { text, .. } => format!("状态 {text}"),
            other => format!("{other:?}").chars().take(120).collect(),
        })
        .collect::<Vec<_>>()
        .join("，")
}

/// RFC 5322 date for the test message.
fn date(secs: i64) -> String {
    const DAYS: [&str; 7] = ["Thu", "Fri", "Sat", "Sun", "Mon", "Tue", "Wed"];
    const MONTHS: [&str; 12] = ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"];
    let days = secs.div_euclid(86_400);
    let rem = secs.rem_euclid(86_400);
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + i64::from(m <= 2);
    format!(
        "{}, {d} {} {y} {:02}:{:02}:{:02} +0000",
        DAYS[days.rem_euclid(7) as usize],
        MONTHS[(m - 1) as usize],
        rem / 3600,
        rem % 3600 / 60,
        rem % 60
    )
}

/// Sends NOOP once a second for up to `secs`, until `done` returns true.
/// Returns the elapsed time if it did.
async fn watch(
    s: &mut Session<Stream>,
    report: &mut Vec<String>,
    what: &str,
    secs: u64,
    mut done: impl FnMut(&[Untagged]) -> bool,
) -> yoji_imap::Result<Option<Duration>> {
    let t0 = Instant::now();
    for _ in 0..secs {
        tokio::time::sleep(Duration::from_secs(1)).await;
        s.noop().await?;
        let got = s.take_unsolicited();
        if !got.is_empty() {
            report.push(format!("  {:.1} 秒，NOOP 报了：{}", t0.elapsed().as_secs_f64(), describe(&got)));
        }
        if done(&got) {
            return Ok(Some(t0.elapsed()));
        }
    }
    report.push(format!("  {secs} 秒内 NOOP 没报{what}"));
    Ok(None)
}

/// Measures how long each method takes to see an inbox count that satisfies
/// `want`: NOOP on a session that keeps the inbox selected, a fresh SELECT,
/// and STATUS from a session with nothing selected. All three run in
/// parallel every half second, for up to 30 seconds.
async fn race(
    watcher: &mut Session<Stream>,
    mut known: u32,
    puller: &mut Session<Stream>,
    asker: &mut Session<Stream>,
    want: impl Fn(u32) -> bool + Copy,
) -> [yoji_imap::Result<Option<Duration>>; 3] {
    let t0 = Instant::now();
    let limit = Duration::from_secs(30);
    let step = Duration::from_millis(500);
    let noop = async {
        while t0.elapsed() < limit {
            watcher.noop().await?;
            for u in watcher.take_unsolicited() {
                match u {
                    Untagged::Exists(n) => known = n,
                    Untagged::Expunge(_) => known = known.saturating_sub(1),
                    _ => {}
                }
            }
            if want(known) {
                return Ok(Some(t0.elapsed()));
            }
            tokio::time::sleep(step).await;
        }
        Ok(None)
    };
    let select = async {
        while t0.elapsed() < limit {
            if want(puller.select("INBOX").await?.exists) {
                return Ok(Some(t0.elapsed()));
            }
            tokio::time::sleep(step).await;
        }
        Ok(None)
    };
    let status = async {
        while t0.elapsed() < limit {
            if asker.status("INBOX", &["MESSAGES"]).await?.messages.is_some_and(want) {
                return Ok(Some(t0.elapsed()));
            }
            tokio::time::sleep(step).await;
        }
        Ok(None)
    };
    let (a, b, c) = tokio::join!(noop, select, status);
    [a, b, c]
}

fn race_line(what: &str, r: &[yoji_imap::Result<Option<Duration>>; 3]) -> String {
    let show = |r: &yoji_imap::Result<Option<Duration>>| match r {
        Ok(Some(d)) => format!("{:.1} 秒", d.as_secs_f64()),
        Ok(None) => "30 秒内没看到".to_owned(),
        Err(e) => format!("出错（{e}）"),
    };
    format!(
        "{what}多久能看到：NOOP（一直选中）{}；每次重新 SELECT {}；STATUS {}",
        show(&r[0]),
        show(&r[1]),
        show(&r[2])
    )
}

async fn run(server: &Server, user: &str, secret: &Secret, report: &mut Vec<String>) -> yoji_imap::Result<()> {
    let mut watcher = login(server, user, secret).await?;
    let sel = watcher.select("INBOX").await?;
    report.push(format!("观察连接选中收件箱：{} 封", sel.exists));
    watcher.noop().await?;
    report.push(format!("第一次 NOOP：{}", describe(&watcher.take_unsolicited())));
    let mut puller = login(server, user, secret).await?;
    let mut asker = login(server, user, secret).await?;
    let mut other = login(server, user, secret).await?;

    let now = yoji_store::now();
    let message = format!(
        "Message-ID: <yoji-noop-{now}@yoji.invalid>\r\nDate: {}\r\nFrom: yoji <noop-test@yoji.invalid>\r\n\
         Subject: =?utf-8?b?{}?=\r\nMIME-Version: 1.0\r\nContent-Type: text/plain; charset=utf-8\r\n\r\n\
         yoji 测试 163 会不会通过 NOOP 报新邮件，几十秒后自动删掉。\r\n",
        date(now),
        b64("yoji NOOP 测试（会自动删掉）")
    );
    let before = sel.exists;
    let appended = other.append("INBOX", &["\\Seen"], message.as_bytes()).await?;
    report.push(format!("另一条连接放进一封测试信（已读），APPENDUID {appended:?}"));
    let new = race(&mut watcher, before, &mut puller, &mut asker, |n| n > before).await;
    report.push(race_line("新邮件", &new));

    let Some((_, uid)) = appended else {
        report.push("服务器没给 APPENDUID，测试信没法自动删，标题是「yoji NOOP 测试（会自动删掉）」".into());
        return Ok(());
    };
    // The watcher's count, as of its last NOOP.
    let _ = watcher.take_unsolicited();
    other.select("INBOX").await?;
    other.uid_store(&uid.to_string(), true, &["\\Flagged"]).await?;
    report.push("另一条连接给测试信加星标".into());
    let flags =
        watch(&mut watcher, report, "标记变化", 10, |u| u.iter().any(|x| matches!(x, Untagged::Fetch(_)))).await?;
    other.uid_store(&uid.to_string(), true, &["\\Deleted"]).await?;
    other.uid_expunge(&uid.to_string()).await?;
    report.push("另一条连接删掉测试信".into());
    let after = before + 1;
    let gone = race(&mut watcher, after, &mut puller, &mut asker, |n| n < after).await;
    report.push(race_line("删除", &gone));
    for s in [&mut other, &mut asker, &mut puller, &mut watcher] {
        let _ = s.logout().await;
    }

    let yes = |r: &yoji_imap::Result<Option<Duration>>| match r {
        Ok(Some(d)) => format!("会（{:.1} 秒）", d.as_secs_f64()),
        _ => "不会".to_owned(),
    };
    let flags = flags.map_or("不会".to_owned(), |d| format!("会（{:.1} 秒）", d.as_secs_f64()));
    report.push(format!("结论：NOOP 报新邮件 {}；报标记变化 {flags}；报删除 {}", yes(&new[0]), yes(&gone[0])));
    Ok(())
}

fn b64(s: &str) -> String {
    const T: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::new();
    for chunk in s.as_bytes().chunks(3) {
        let b = [chunk[0], *chunk.get(1).unwrap_or(&0), *chunk.get(2).unwrap_or(&0)];
        let n = (u32::from(b[0]) << 16) | (u32::from(b[1]) << 8) | u32::from(b[2]);
        for i in 0..4 {
            if i <= chunk.len() {
                out.push(T[(n >> (18 - 6 * i) & 63) as usize] as char);
            } else {
                out.push('=');
            }
        }
    }
    out
}

/// Runs the probe and returns its report, one line per step. An error ends
/// it early and is reported in the last line.
pub async fn probe_noop(server: Server, user: String, secret: Secret) -> Vec<String> {
    let mut report = Vec::new();
    if let Err(e) = run(&server, &user, &secret, &mut report).await {
        report.push(format!("测试中断：{e}"));
    }
    report
}

#[cfg(test)]
mod tests {
    #[test]
    fn helpers() {
        assert_eq!(super::date(1_792_281_600 + 3_723), "Sun, 18 Oct 2026 01:02:03 +0000");
        assert_eq!(super::b64("yoji"), "eW9qaQ==");
        assert_eq!(super::b64("测试"), "5rWL6K+V");
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn runs_against_fakeimap_and_cleans_up() {
        let server = fakeimap::FakeImap::start(fakeimap::Personality::coremail()).await.unwrap();
        server.add_user("me@163.com", "secret");
        server.deliver("INBOX", b"Subject: x\r\n\r\nbody\r\n", &[]);
        let secret = crate::Secret::Password("secret".into());
        let report = super::probe_noop(crate::Server::Plain(server.addr()), "me@163.com".into(), secret).await;
        assert!(report.last().unwrap().starts_with("结论："), "{report:#?}");
        assert_eq!(server.messages("INBOX").len(), 1, "the test message is gone");
    }
}
