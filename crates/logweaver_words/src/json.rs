//! An answer as JSON lines.

use std::io::{self, Write};

use logweaver_answer::Answer;

/// Writes `answer` as JSON lines, one object a line.
///
/// First an object with `"list": "answer"`, the PCs, the window and the sight. Then one object for each item of each
/// list, in the answer's order, its fields beside `"list"`, the name of its list.
///
/// Control and direction characters of the logs and the line and paragraph separators are written as `\u` escapes: the
/// output is safe on a terminal, and a reader that splits text at any of Unicode's line ends gets whole objects.
pub fn write(out: &mut dyn Write, answer: &Answer) -> io::Result<()> {
    let hosts = serde_json::to_string(&answer.hosts)?;
    let window = serde_json::to_string(&answer.window)?;
    let sight = serde_json::to_string(&answer.sight)?;
    let head = format!("{{\"hosts\":{hosts},\"window\":{window},\"sight\":{sight}}}");
    item(out, "answer", &head)?;
    list(out, "failures", answer.failures.iter().map(serde_json::to_string))?;
    list(out, "lines", answer.lines.iter().map(serde_json::to_string))?;
    list(out, "runs", answer.runs.iter().map(serde_json::to_string))?;
    list(out, "changes", answer.changes.iter().map(serde_json::to_string))?;
    list(out, "beside", answer.beside.iter().map(serde_json::to_string))?;
    list(out, "history", answer.history.iter().map(serde_json::to_string))?;
    list(out, "quiet", answer.quiet.iter().map(serde_json::to_string))?;
    list(out, "slow", answer.slow.iter().map(serde_json::to_string))?;
    list(out, "gaps", answer.gaps.iter().map(serde_json::to_string))
}

/// Writes the items of the list `name`, each given as JSON.
fn list(out: &mut dyn Write, name: &str, items: impl Iterator<Item = serde_json::Result<String>>) -> io::Result<()> {
    for json in items {
        item(out, name, &json?)?;
    }
    Ok(())
}

/// Writes one item of the list `name`: the fields of the object `json`, else `json` itself as `"value"`.
fn item(out: &mut dyn Write, name: &str, json: &str) -> io::Result<()> {
    let line = match json.strip_prefix('{') {
        Some("}") => format!("{{\"list\":\"{name}\"}}"),
        Some(fields) => format!("{{\"list\":\"{name}\",{fields}"),
        None => format!("{{\"list\":\"{name}\",\"value\":{json}}}"),
    };
    writeln!(out, "{}", harmless(&line))
}

/// `json` with each character a terminal may act on as a `\u` escape. They stand inside strings only, and all of them
/// lie in the basic plane, so four digits name each.
fn harmless(json: &str) -> String {
    let mut out = String::with_capacity(json.len());
    for c in json.chars() {
        let is_line_or_direction = matches!(
            c,
            '\u{61c}' | '\u{200e}'..='\u{200f}' | '\u{2028}'..='\u{202e}' | '\u{2066}'..='\u{2069}'
        );
        if c.is_control() || is_line_or_direction {
            let escaped = format!("\\u{:04x}", u32::from(c));
            out.push_str(&escaped);
        } else {
            out.push(c);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use exact_units::Count;
    use logweaver_answer::{Gap, Sight, Utc, Window};
    use logweaver_core::Level;
    use logweaver_query::fakes::{line, with_field};
    use serde_json::Value;

    use super::*;

    const WINDOW: Window = Window {
        from: Utc(10),
        to: Utc(20),
    };

    fn written(answer: &Answer) -> (String, Vec<Value>) {
        let mut out = Vec::new();
        write(&mut out, answer).unwrap();
        let text = String::from_utf8(out).unwrap();
        let objects = text.lines().map(|line| serde_json::from_str(line).unwrap()).collect();
        (text, objects)
    }

    fn lists(objects: &[Value]) -> Vec<&str> {
        objects
            .iter()
            .map(|o| o.get("list").unwrap().as_str().unwrap())
            .collect()
    }

    /// The first item of `list`.
    fn first<'a>(objects: &'a [Value], list: &str) -> &'a Value {
        let mut of_list = objects.iter().filter(|o| o.get("list").unwrap() == list);
        of_list.next().unwrap()
    }

    #[test]
    fn an_empty_answer_is_its_head_alone() {
        let (_, objects) = written(&Answer::empty("north", WINDOW, Sight::Plain));
        assert_eq!(lists(&objects), ["answer"]);
        let head = objects.first().unwrap();
        assert_eq!(head.pointer("/hosts/0").unwrap(), "north");
        assert_eq!(head.pointer("/window/from").unwrap(), 10);
        assert_eq!(head.pointer("/sight").unwrap(), "Plain");
    }

    #[test]
    fn each_item_is_an_object_with_its_list() {
        let mut answer = Answer::empty("north", WINDOW, Sight::Plain);
        answer.lines = vec![
            with_field(line(11, "backupd", Level::Warn, "slow"), "job", "42"),
            line(12, "mailer", Level::Info, "sent"),
        ];
        answer.gaps = vec![Gap::Cut {
            what: "lines".to_owned(),
            given: Count::new(2),
            of: None,
        }];
        let (_, objects) = written(&answer);
        assert_eq!(lists(&objects), ["answer", "lines", "lines", "gaps"]);
        let first_line = first(&objects, "lines");
        assert_eq!(first_line.pointer("/message").unwrap(), "slow");
        assert_eq!(first_line.pointer("/level").unwrap(), "WARN");
        assert_eq!(first_line.pointer("/fields/0/name").unwrap(), "job");
        assert_eq!(first(&objects, "gaps").pointer("/Cut/given").unwrap(), 2);
    }

    #[test]
    fn a_message_stays_on_its_line_and_moves_no_terminal() {
        let evil = "a\nb\u{1b}[2J\u{9b}2J\u{202e}c \\ \" é";
        let mut answer = Answer::empty("north", WINDOW, Sight::Plain);
        answer.lines = vec![line(11, "backupd", Level::Info, evil)];
        let (text, objects) = written(&answer);
        assert_eq!(text.lines().count(), 2);
        assert!(!text.contains(['\u{1b}', '\u{9b}', '\u{202e}']), "{text:?}");
        assert_eq!(first(&objects, "lines").pointer("/message").unwrap(), evil);
    }

    /// Asserts that `c` in a message is written as `escaped` and reads back.
    fn is_escaped(c: char, escaped: &str) {
        let message = format!("a{c}b");
        let mut answer = Answer::empty("north", WINDOW, Sight::Plain);
        answer.lines = vec![line(11, "backupd", Level::Info, &message)];
        let (text, objects) = written(&answer);
        assert!(!text.contains(c) && text.contains(&format!("a{escaped}b")), "{text:?}");
        assert_eq!(first(&objects, "lines").pointer("/message").unwrap(), &message);
    }

    #[test]
    fn a_left_to_right_mark_is_escaped() {
        is_escaped('\u{200e}', "\\u200e");
    }

    #[test]
    fn a_right_to_left_mark_is_escaped() {
        is_escaped('\u{200f}', "\\u200f");
    }

    #[test]
    fn an_arabic_letter_mark_is_escaped() {
        is_escaped('\u{61c}', "\\u061c");
    }

    #[test]
    fn a_line_separator_is_escaped() {
        is_escaped('\u{2028}', "\\u2028");
    }

    #[test]
    fn a_paragraph_separator_is_escaped() {
        is_escaped('\u{2029}', "\\u2029");
    }
}
