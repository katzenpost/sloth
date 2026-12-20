//! Polls in a group, katzenqt's tally protocol, read and written by pigeonhole_protocols'
//! katzenqt1 tally module: what the UI needs around it, a poll as typed, a new poll, and the
//! sync messages a group's lines say are owed.

use pigeonhole_protocols::protocols::katzenqt1::client::LineView;
use pigeonhole_protocols::protocols::katzenqt1::tally::{self, Mode, Polls};
use pigeonhole_protocols::protocols::katzenqt1::wire::Tally;
use rand::RngCore;

/// The longest topic, in characters.
pub const TOPIC_MAX: usize = 200;
/// The longest option, in characters.
pub const OPTION_MAX: usize = 100;
/// The most options a poll made here has.
pub const OPTIONS_MAX: usize = 20;

/// A poll as typed, `topic | option | option …`: its topic and options, or why not.
pub fn parse(spec: &str) -> Result<(String, Vec<String>), String> {
    let mut parts = spec.split('|').map(|p| crate::text::identifier(p, usize::MAX));
    let topic = parts.next().unwrap_or_default();
    let options: Vec<String> = parts.filter(|o| !o.is_empty()).collect();
    if topic.is_empty() {
        return Err("A poll needs a topic: the question, then | and each option.".into());
    }
    if options.len() < 2 {
        return Err("A poll needs two options or more, each after a |.".into());
    }
    if options.len() > OPTIONS_MAX {
        return Err(format!("{OPTIONS_MAX} options at most."));
    }
    if topic.chars().count() > TOPIC_MAX {
        return Err(format!("The topic is too long: {TOPIC_MAX} characters at most."));
    }
    if options.iter().any(|o| o.chars().count() > OPTION_MAX) {
        return Err(format!("An option is too long: {OPTION_MAX} characters at most."));
    }
    Ok((topic, options))
}

/// A new poll's create, under a fresh survey id, made by the member whose key is `me`.
pub fn create(topic: &str, mode: Mode, options: &[String], me: &[u8]) -> Tally {
    let mut survey_id = [0u8; 16];
    rand::thread_rng().fill_bytes(&mut survey_id);
    tally::create(&survey_id, topic, mode, options, me)
}

/// The sync requests and responses a group's lines say we owe, less those sent and not yet back
/// as lines of ours, so that each goes once.
#[derive(Default)]
pub struct Sync {
    sent: Vec<Tally>,
}

impl Sync {
    pub fn due(&mut self, polls: &Polls, lines: &[LineView]) -> Vec<Tally> {
        // Once ours is a line, the tally module sees it, and stops asking for it.
        self.sent.retain(|t| !lines.iter().any(|l| l.mine && l.line.tally.as_ref() == Some(t)));
        let mut out = Vec::new();
        for t in polls.answers(lines).into_iter().chain(polls.requests(lines)) {
            if !self.sent.contains(&t) && !out.contains(&t) {
                out.push(t);
            }
        }
        self.sent.extend(out.iter().cloned());
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use pigeonhole_protocols::protocols::katzenqt1::engine::Line;
    use pigeonhole_protocols::protocols::katzenqt1::wire::{MSG_TALLY_SYNC_REQ, MSG_TALLY_SYNC_RESP, MSG_TALLY_VOTE};

    #[test]
    fn typed_polls() {
        assert_eq!(parse("Lunch? | Mon |Tue| "), Ok(("Lunch?".into(), vec!["Mon".into(), "Tue".into()])));
        assert!(parse("| a | b").is_err());
        assert!(parse("Lunch? | Mon").is_err());
        assert!(parse(&format!("t{}", " | x".repeat(OPTIONS_MAX + 1))).is_err());
        assert!(parse(&format!("{} | a | b", "x".repeat(TOPIC_MAX + 1))).is_err());
        // What cannot be shown on one line is not kept.
        assert_eq!(parse("a\u{202e}b | c\nd | e").unwrap(), ("ab".into(), vec!["c d".into(), "e".into()]));
    }

    fn line(id: usize, sender: &[u8], mine: bool, t: Tally) -> LineView {
        LineView { line: Line { id, sender: sender.to_vec(), tally: Some(t), ..Line::default() }, mine, acked: false, from: String::new() }
    }

    /// A member who missed a poll asks for it once, and a member holding it answers once, though
    /// the lines are read again before what was sent comes back.
    #[test]
    fn sync_goes_once() {
        let (alice, carol) = ([1u8; 32], [3u8; 32]);
        let c = create("Lunch?", Mode::Approval, &["Mon".into(), "Tue".into()], &alice);
        let s = c.survey_id.clone();
        let vote = Tally { kind: MSG_TALLY_VOTE, survey_id: s.clone(), choice: Some(vec![("s0".into(), "yes".into())]), ..Tally::default() };

        let mut carol_lines = vec![line(1, &alice, false, vote.clone())];
        let mut sync = Sync::default();
        let p = Polls::from_lines(&carol_lines, &carol);
        let asked = sync.due(&p, &carol_lines);
        assert_eq!(asked.len(), 1);
        assert_eq!(asked[0].kind, MSG_TALLY_SYNC_REQ);
        assert!(sync.due(&p, &carol_lines).is_empty(), "not again while it is on its way");
        carol_lines.push(line(2, &carol, true, asked[0].clone()));
        assert!(sync.due(&Polls::from_lines(&carol_lines, &carol), &carol_lines).is_empty());

        let mut alice_lines = vec![line(1, &alice, true, c), line(2, &alice, true, vote), line(3, &carol, false, asked[0].clone())];
        let mut sync = Sync::default();
        let p = Polls::from_lines(&alice_lines, &alice);
        let answer = sync.due(&p, &alice_lines);
        assert_eq!(answer.len(), 1);
        assert_eq!(answer[0].kind, MSG_TALLY_SYNC_RESP);
        assert!(sync.due(&p, &alice_lines).is_empty());
        alice_lines.push(line(4, &alice, true, answer[0].clone()));
        assert!(sync.due(&Polls::from_lines(&alice_lines, &alice), &alice_lines).is_empty());

        carol_lines.push(line(3, &alice, false, answer[0].clone()));
        let p = Polls::from_lines(&carol_lines, &carol);
        assert_eq!(p.at(3).unwrap().view().unwrap().options[0].yes, 1, "the answer brings the poll, alice's vote in it");
    }
}
