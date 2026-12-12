//! Meeting invitations in a CalDAV calendar (RFC 4791).
//!
//! An invitation is added once it is answered or when the user asks, and
//! removed when it is declined or cancelled. Only events that yoji added are
//! tracked here. Some servers add invitations to the calendar themselves
//! (Google and Fastmail do); such an event is found by its UID and updated
//! instead of being added a second time.

use url::Url;

use crate::carddav::{collection, new_href, path_of};
use crate::client::{Client, Error, Put};
use crate::xml::CALDAV;

const ICS: &str = "text/calendar; charset=utf-8";

/// Returns the href and ETag of the event `uid` in `calendar`, if present.
pub async fn find_event(client: &Client, calendar: &str, uid: &str) -> Result<Option<(String, Option<String>)>, Error> {
    let base = collection(calendar)?;
    let body = format!(
        "<?xml version=\"1.0\" encoding=\"utf-8\"?>\n<c:calendar-query xmlns:d=\"DAV:\" xmlns:c=\"{CALDAV}\">\
         <d:prop><d:getetag/></d:prop><c:filter><c:comp-filter name=\"VCALENDAR\"><c:comp-filter name=\"VEVENT\">\
         <c:prop-filter name=\"UID\"><c:text-match collation=\"i;octet\">{}</c:text-match></c:prop-filter>\
         </c:comp-filter></c:comp-filter></c:filter></c:calendar-query>",
        crate::discover::esc(uid)
    );
    let (ms, _) = client.report(&base, "1", &body).await?;
    Ok(ms
        .responses
        .into_iter()
        .filter(|r| r.status.is_none_or(|s| s < 300) && !r.href.ends_with('/'))
        .map(|r| (path_of(&r.href), r.etag()))
        .next())
}

fn at(base: &Url, href: &str) -> Result<Url, Error> {
    base.join(href).map_err(|_| Error::Bad(format!("看不懂服务器给的地址：{href}")))
}

/// Stores the event `ics` (as built by [`yoji_mime::ics::for_calendar`]) in
/// `calendar` and returns its href and ETag.
///
/// The event overwrites the copy yoji stored before (`known`). Otherwise it
/// is created, or it overwrites an existing event with the same UID.
pub async fn put_event(
    client: &Client,
    calendar: &str,
    uid: &str,
    ics: &str,
    known: Option<(String, Option<String>)>,
) -> Result<(String, Option<String>), Error> {
    let base = collection(calendar)?;
    if let Some((href, etag)) = known {
        let url = at(&base, &href)?;
        match client.put(&url, ics, ICS, Put::Over(etag)).await {
            Ok(etag) => return Ok((href, etag)),
            // Changed on the server since: the organizer's newer copy wins.
            Err(Error::Changed) => return Ok((href.clone(), client.put(&url, ics, ICS, Put::Over(None)).await?)),
            // Deleted on the server: create it again.
            Err(Error::NotFound) => {}
            Err(e) => return Err(e),
        }
    }
    let href = new_href(&base, uid, "ics");
    match client.put(&at(&base, &href)?, ics, ICS, Put::New).await {
        Ok(etag) => Ok((href, etag)),
        // Already present, under this name or another (no-uid-conflict).
        Err(Error::Changed | Error::Status(403 | 409, _)) => {
            let (href, etag) = find_event(client, calendar, uid)
                .await?
                .ok_or_else(|| Error::Bad("日历不让放这个会议，里面也没找到同一个会议".into()))?;
            Ok((href.clone(), client.put(&at(&base, &href)?, ics, ICS, Put::Over(etag)).await?))
        }
        Err(e) => Err(e),
    }
}

/// Removes the event from the calendar without the server notifying the
/// organizer, since yoji replies by mail.
pub async fn delete_event(client: &Client, calendar: &str, href: &str, etag: Option<&str>) -> Result<(), Error> {
    let url = at(&collection(calendar)?, href)?;
    let mut headers = vec![("Schedule-Reply", "F".to_owned())];
    if let Some(e) = etag {
        headers.push(("If-Match", e.to_owned()));
    }
    let mut r = client.send("DELETE", &url, &headers, None).await?;
    if r.status == 412 {
        // Changed on the server since: delete it anyway.
        r = client.send("DELETE", &url, &headers[..1], None).await?;
    }
    match r.status {
        200..=299 | 404 | 410 => Ok(()),
        _ => Err(crate::client::failure(&r)),
    }
}
