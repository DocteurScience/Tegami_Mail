//! The copy of an invitation that goes into the reader's own calendar
//! (docs/DESIGN.md, "Agenda"): the event as the organizer sent it, with the
//! reader's attendee line carrying their answer, under the iTIP method
//! Evolution Data Server's `ReceiveObjects` acts on.

use super::ics::{split_line, split_unquoted};

/// `ics` as Evolution Data Server should receive it: `method` on the
/// document (REQUEST adds or updates the event, CANCEL removes it) and,
/// given a `partstat`, the reader's own attendee lines — matched on any of
/// `mine` — set to it, without their request for an answer.
///
/// The answer has to be in the copy: EDS files an event the reader declined
/// as declined (or not at all), and a calendar shows an accepted meeting
/// differently from one still waiting for an answer. Lines come back
/// unfolded: libical reads lines of any length, and the organizer's own
/// text is left exactly as it was written.
pub(crate) fn calendar_copy(
    ics: &str,
    mine: &[String],
    partstat: Option<&str>,
    method: &str,
) -> String {
    let mut out: Vec<String> = Vec::new();
    let mut depth = 0usize;
    for line in unfolded(ics) {
        let upper = line.to_ascii_uppercase();
        let name = upper.split([':', ';']).next().unwrap_or("").trim();
        match name {
            // The document's own method gives way to the one asked for.
            "METHOD" if depth == 1 => continue,
            "BEGIN" => {
                depth += 1;
                let top = depth == 1 && upper.trim() == "BEGIN:VCALENDAR";
                out.push(line);
                if top {
                    out.push(format!("METHOD:{method}"));
                }
                continue;
            }
            "END" => depth = depth.saturating_sub(1),
            "ATTENDEE" => {
                if let Some(answered) = partstat.and_then(|p| answered(&line, mine, p)) {
                    out.push(answered);
                    continue;
                }
            }
            _ => {}
        }
        out.push(line);
    }
    let mut text = out.join("\r\n");
    text.push_str("\r\n");
    text
}

/// The document's content lines with their continuations joined, blank
/// lines dropped.
fn unfolded(ics: &str) -> Vec<String> {
    let mut lines: Vec<String> = Vec::new();
    for raw in ics.split('\n') {
        let line = raw.strip_suffix('\r').unwrap_or(raw);
        match line.strip_prefix([' ', '\t']) {
            Some(rest) if !lines.is_empty() => {
                if let Some(last) = lines.last_mut() {
                    last.push_str(rest);
                }
            }
            _ if line.trim().is_empty() => {}
            _ => lines.push(line.to_string()),
        }
    }
    lines
}

/// An attendee line rewritten with `partstat`, when it is the reader's;
/// `None` for anyone else's.
fn answered(line: &str, mine: &[String], partstat: &str) -> Option<String> {
    let parsed = split_line(line)?;
    let raw = parsed.raw.trim();
    let address = if raw.len() >= 7 && raw[..7].eq_ignore_ascii_case("mailto:") {
        &raw[7..]
    } else {
        raw
    };
    if !mine.iter().any(|m| m.eq_ignore_ascii_case(address.trim())) {
        return None;
    }
    // The head ends at the first colon outside a quoted parameter, as in
    // `split_line`: a name like CN="Doe: Jane" holds one.
    let mut quoted = false;
    let colon = line.char_indices().find_map(|(i, c)| match c {
        '"' => {
            quoted = !quoted;
            None
        }
        ':' if !quoted => Some(i),
        _ => None,
    })?;
    let (head, value) = (&line[..colon], &line[colon + 1..]);
    let mut parts = split_unquoted(head, ';');
    let mut rebuilt = parts.next()?.to_string();
    for param in parts {
        let key = param.split('=').next().unwrap_or("").trim();
        if key.eq_ignore_ascii_case("PARTSTAT") || key.eq_ignore_ascii_case("RSVP") {
            continue;
        }
        rebuilt.push(';');
        rebuilt.push_str(param);
    }
    Some(format!("{rebuilt};PARTSTAT={partstat}:{value}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    const INVITE: &str = "BEGIN:VCALENDAR\r\nPRODID:-//Example//EN\r\nVERSION:2.0\r\n\
        METHOD:REQUEST\r\nBEGIN:VEVENT\r\nUID:abc@example.org\r\nSEQUENCE:2\r\n\
        SUMMARY:Design review\r\nORGANIZER;CN=Ada:mailto:ada@example.org\r\n\
        ATTENDEE;CN=\"Doe: Jane\";ROLE=REQ-PARTICIPANT;PARTSTAT=NEEDS-ACTION;\r\n RSVP=TRUE:mailto:Jane@Example.org\r\n\
        ATTENDEE;CN=Bob;PARTSTAT=ACCEPTED:mailto:bob@example.org\r\n\
        END:VEVENT\r\nEND:VCALENDAR\r\n";

    fn mine() -> Vec<String> {
        vec!["jane@example.org".to_string()]
    }

    /// Accepting writes the answer on the reader's own line only, whatever
    /// the case of the address and however the line was folded, and keeps
    /// the method once, at the top.
    #[test]
    fn the_readers_line_carries_the_answer() {
        let copy = calendar_copy(INVITE, &mine(), Some("ACCEPTED"), "REQUEST");
        assert!(copy.contains(
            "ATTENDEE;CN=\"Doe: Jane\";ROLE=REQ-PARTICIPANT;PARTSTAT=ACCEPTED:mailto:Jane@Example.org\r\n"
        ));
        assert!(!copy.contains("RSVP=TRUE"));
        assert!(copy.contains("ATTENDEE;CN=Bob;PARTSTAT=ACCEPTED:mailto:bob@example.org\r\n"));
        assert_eq!(copy.matches("METHOD:").count(), 1);
        assert!(copy.starts_with("BEGIN:VCALENDAR\r\nMETHOD:REQUEST\r\n"));
        // What the reader reads back is the same event.
        let read = crate::mail::invite::parse(&copy).unwrap();
        assert_eq!((read.uid.as_str(), read.sequence), ("abc@example.org", 2));
        assert_eq!(read.me(&mine()).unwrap().status, "ACCEPTED");
    }

    /// A cancellation goes in under CANCEL, the attendees as they were; a
    /// document with no method gets one.
    #[test]
    fn the_method_is_the_one_asked_for() {
        let copy = calendar_copy(INVITE, &mine(), None, "CANCEL");
        assert!(copy.starts_with("BEGIN:VCALENDAR\r\nMETHOD:CANCEL\r\n"));
        assert!(!copy.contains("METHOD:REQUEST"));
        assert!(copy.contains("PARTSTAT=NEEDS-ACTION;RSVP=TRUE"));
        let bare = INVITE.replace("METHOD:REQUEST\r\n", "");
        let copy = calendar_copy(&bare, &mine(), Some("TENTATIVE"), "REQUEST");
        assert_eq!(copy.matches("METHOD:REQUEST").count(), 1);
        assert!(copy.contains("PARTSTAT=TENTATIVE:mailto:Jane@Example.org"));
    }

    /// Someone not on the list leaves every line as it was.
    #[test]
    fn a_stranger_changes_nothing() {
        let copy = calendar_copy(
            INVITE,
            &["nobody@x.org".to_string()],
            Some("DECLINED"),
            "REQUEST",
        );
        assert!(!copy.contains("DECLINED"));
    }
}
