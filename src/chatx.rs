//! Chat extras carried inside ordinary messages, so they work in every room
//! (public, user servers, direct messages) without new network messages:
//!
//! * reactions — `[react:<message id>:<emoji>]`; sending the same one again
//!   takes it back (each person's reactions toggle);
//! * replies — `[re:<message id>] text`;
//! * polls — `[poll]Question` and `- option` lines; votes `[vote:<poll id>:<n>]`
//!   (a later vote by the same person replaces the earlier one).
//!
//! Reaction and vote messages are not shown as messages of their own.

use std::collections::HashMap;

/// The quick reactions offered on a message.
pub const QUICK: [&str; 8] = ["👍", "❤️", "😂", "😮", "😢", "🔥", "🎉", "👀"];

pub fn react_body(target: &str, emoji: &str) -> String {
    format!("[react:{target}:{emoji}]")
}

pub fn parse_react(body: &str) -> Option<(&str, &str)> {
    let inner = body.trim().strip_prefix("[react:")?.strip_suffix(']')?;
    let (t, e) = inner.split_once(':')?;
    (!t.is_empty() && !e.is_empty() && e.chars().count() <= 8).then_some((t, e))
}

pub fn reply_body(target: &str, text: &str) -> String {
    format!("[re:{target}] {text}")
}

/// (the message answered, the text)
pub fn parse_reply(body: &str) -> Option<(&str, &str)> {
    let rest = body.strip_prefix("[re:")?;
    let (t, text) = rest.split_once(']')?;
    (!t.is_empty() && !t.contains(char::is_whitespace)).then_some((t, text.strip_prefix(' ').unwrap_or(text)))
}

pub fn poll_body(question: &str, options: &[String]) -> String {
    let mut s = format!("[poll]{}", question.trim());
    for o in options {
        s.push_str("\n- ");
        s.push_str(o.trim());
    }
    s
}

/// (question, options)
pub fn parse_poll(body: &str) -> Option<(String, Vec<String>)> {
    let rest = body.strip_prefix("[poll]")?;
    let mut lines = rest.lines();
    let q = lines.next()?.trim().to_string();
    let opts: Vec<String> = lines.filter_map(|l| l.trim().strip_prefix("- ").map(|o| o.trim().to_string())).filter(|o| !o.is_empty()).take(10).collect();
    (opts.len() >= 2).then_some((q, opts))
}

/// "/poll Question | a | b" typed in the composer → a poll message.
pub fn poll_command(input: &str) -> Option<String> {
    let rest = input.trim().strip_prefix("/poll ")?;
    let parts: Vec<String> = rest.split('|').map(|p| p.trim().to_string()).filter(|p| !p.is_empty()).collect();
    (parts.len() >= 3).then(|| poll_body(&parts[0], &parts[1..]))
}

pub fn vote_body(poll: &str, n: usize) -> String {
    format!("[vote:{poll}:{n}]")
}

pub fn parse_vote(body: &str) -> Option<(&str, usize)> {
    let inner = body.trim().strip_prefix("[vote:")?.strip_suffix(']')?;
    let (p, n) = inner.rsplit_once(':')?;
    Some((p, n.parse().ok()?))
}

/// Messages that only change another message (not shown on their own).
pub fn is_hidden(body: &str) -> bool {
    parse_react(body).is_some() || parse_vote(body).is_some()
}

/// Reactions per message: emoji → who (author key, name), in first-seen order.
/// `msgs`: (author key, name, body) oldest first.
pub fn reactions<'a>(msgs: impl Iterator<Item = (&'a str, &'a str, &'a str)>) -> HashMap<String, Vec<(String, Vec<(String, String)>)>> {
    let mut out: HashMap<String, Vec<(String, Vec<(String, String)>)>> = HashMap::new();
    for (who, name, body) in msgs {
        let Some((target, emoji)) = parse_react(body) else { continue };
        let list = out.entry(target.to_string()).or_default();
        let pos = match list.iter().position(|(e, _)| e == emoji) {
            Some(p) => p,
            None => {
                list.push((emoji.to_string(), Vec::new()));
                list.len() - 1
            }
        };
        let people = &mut list[pos].1;
        match people.iter().position(|(w, _)| w == who) {
            Some(i) => {
                people.remove(i);
            }
            None => people.push((who.to_string(), name.to_string())),
        }
    }
    for list in out.values_mut() {
        list.retain(|(_, p)| !p.is_empty());
    }
    out.retain(|_, l| !l.is_empty());
    out
}

/// Votes per poll: author → chosen option (the latest vote counts).
pub fn votes<'a>(msgs: impl Iterator<Item = (&'a str, &'a str)>) -> HashMap<String, HashMap<String, usize>> {
    let mut out: HashMap<String, HashMap<String, usize>> = HashMap::new();
    for (who, body) in msgs {
        if let Some((poll, n)) = parse_vote(body) {
            out.entry(poll.to_string()).or_default().insert(who.to_string(), n);
        }
    }
    out
}

/// Is `name` mentioned (as @name, or the name as a whole word)?
pub fn mentions(body: &str, name: &str) -> bool {
    let name = name.trim();
    if name.chars().count() < 2 {
        return false;
    }
    let b = body.to_lowercase();
    let n = name.to_lowercase();
    let mut from = 0;
    while let Some(i) = b[from..].find(&n) {
        let at = from + i;
        let before = b[..at].chars().next_back();
        let after = b[at + n.len()..].chars().next();
        let edge = |c: Option<char>| c.map(|c| !c.is_alphanumeric()).unwrap_or(true);
        if edge(before) && edge(after) {
            return true;
        }
        from = at + n.len();
    }
    false
}

/// A short one-line preview of a message (for reply quotes).
pub fn snippet(body: &str, max: usize) -> String {
    let body = parse_reply(body).map(|(_, t)| t).unwrap_or(body);
    let line = body.lines().find(|l| !l.trim().is_empty()).unwrap_or("").trim();
    let line = line.strip_prefix("[poll]").unwrap_or(line);
    if line.chars().count() > max {
        format!("{}…", line.chars().take(max).collect::<String>())
    } else {
        line.to_string()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reactions_toggle_per_person() {
        let m = [
            ("a", "Alice", "[react:m1:👍]"),
            ("b", "Bob", "[react:m1:👍]"),
            ("a", "Alice", "[react:m1:🔥]"),
            ("b", "Bob", "[react:m1:👍]"), // Bob takes it back
            ("c", "Carol", "hello"),
        ];
        let r = reactions(m.iter().map(|(a, b, c)| (*a, *b, *c)));
        let l = &r["m1"];
        assert_eq!(l.len(), 2);
        assert_eq!(l[0].0, "👍");
        assert_eq!(l[0].1, vec![("a".to_string(), "Alice".to_string())]);
        assert_eq!(l[1].0, "🔥");
    }

    #[test]
    fn replies_polls_votes() {
        assert_eq!(parse_reply("[re:abc] yes!"), Some(("abc", "yes!")));
        assert_eq!(parse_reply("[re: x] no"), None);
        let p = poll_command("/poll Where? | Cinema | Park | Home").unwrap();
        let (q, o) = parse_poll(&p).unwrap();
        assert_eq!(q, "Where?");
        assert_eq!(o, vec!["Cinema", "Park", "Home"]);
        assert!(poll_command("/poll only one | x").is_none());
        let v = votes([("a", "[vote:p1:0]"), ("b", "[vote:p1:1]"), ("a", "[vote:p1:2]")].into_iter());
        assert_eq!(v["p1"]["a"], 2);
        assert_eq!(v["p1"].len(), 2);
        assert!(is_hidden("[vote:p1:0]") && is_hidden("[react:x:👍]") && !is_hidden("[re:x] hi"));
    }

    #[test]
    fn mentions_are_whole_words() {
        assert!(mentions("привет, Sinus!", "Sinus"));
        assert!(mentions("@sinus глянь", "Sinus"));
        assert!(!mentions("sinusoid", "Sinus"));
        assert!(!mentions("hi", "A"));
    }
}
