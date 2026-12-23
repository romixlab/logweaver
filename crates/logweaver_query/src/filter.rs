//! Which lines a question is about, tested on lines and, earlier and cheaper, on callsites.

use logweaver_answer::{About, Line, Shown};
use logweaver_core::{CallsiteDefOwned, Level, TraceId};

/// The filter of a question's [`About`], prepared once for many lines.
#[derive(Clone, Debug)]
pub struct Filter {
    about: About,
    /// The text asked for in lower case; empty when every line has it.
    text: String,
}

impl Filter {
    /// The filter `about` describes.
    pub fn new(about: &About) -> Self {
        Self {
            about: about.clone(),
            text: about.text.as_deref().map(str::to_lowercase).unwrap_or_default(),
        }
    }

    /// Whether lines of callsite `def` can pass: its level, its target and the names of its fields. A source leaves
    /// out the records of the other callsites before it decodes their arguments.
    pub fn callsite(&self, def: &CallsiteDefOwned) -> bool {
        let named = |name: &str| def.fields.iter().any(|field| field.name == name);
        self.site(def.level, &def.target) && self.about.fields.iter().all(|asked| named(&asked.name))
    }

    /// Whether the log of program `unit` can hold lines that pass.
    pub fn unit(&self, unit: &str) -> bool {
        self.about.units.is_empty() || self.about.units.iter().any(|asked| asked == unit)
    }

    /// Whether `line` passes every part. A hidden value matches neither a field's value nor text.
    pub fn line(&self, line: &Line) -> bool {
        self.unit(&line.place.unit)
            && self.site(line.level, &line.target)
            && self.values(line)
            && self.trace(line.trace)
    }

    /// Whether the fields and the text of `line` pass. A source tests them before it looks for the line's trace.
    pub(crate) fn values(&self, line: &Line) -> bool {
        let is = |name: &str, value: &str| line.field(name) == Some(value);
        self.about.fields.iter().all(|asked| is(&asked.name, &asked.value)) && self.text(line)
    }

    /// Whether a line of `trace` passes.
    pub(crate) fn trace(&self, trace: Option<TraceId>) -> bool {
        self.about.trace.is_none() || self.about.trace == trace
    }

    /// Whether a level and a target pass.
    fn site(&self, level: Level, target: &str) -> bool {
        let targets = &self.about.targets;
        self.about.level.is_none_or(|most| level <= most)
            && (targets.is_empty() || targets.iter().any(|prefix| under(target, prefix)))
    }

    /// Whether the message or a shown field of `line` holds the text. The shapes of hidden values are no part of the
    /// message here.
    fn text(&self, line: &Line) -> bool {
        if self.text.is_empty() {
            return true;
        }
        let holds = |text: &str| text.to_lowercase().contains(&self.text);
        let mut message = line.message.clone();
        for field in &line.fields {
            match &field.value {
                Shown::Value(value) if holds(value) => return true,
                Shown::Value(_) => {}
                Shown::Hidden(shape) if shape.is_empty() => {}
                Shown::Hidden(shape) => message = message.replace(shape.as_str(), "\0"),
                // A kind of value not known here is not known to be shown
                Shown::Unknown(_) => return false,
            }
        }
        holds(&message)
    }
}

/// Whether `target` is `prefix` or lies under it: a prefix ends at a `::`.
fn under(target: &str, prefix: &str) -> bool {
    let prefix = prefix.trim_end_matches("::");
    prefix.is_empty()
        || target
            .strip_prefix(prefix)
            .is_some_and(|rest| rest.is_empty() || rest.starts_with("::"))
}

#[cfg(test)]
mod tests {
    use logweaver_answer::{About, Field, FieldIs, Line, Place, Shown, SourceKind, Utc};
    use logweaver_core::{Level, TraceId};

    use super::{Filter, under};

    fn line() -> Line {
        Line {
            at: Utc(5),
            error: None,
            place: Place {
                host: "north".to_owned(),
                unit: "mailer".to_owned(),
                source: SourceKind::Run,
                run: "1".to_owned(),
            },
            level: Level::Warn,
            target: "mail::send".to_owned(),
            kind: "sent {bytes} to {to}".to_owned(),
            message: "Sent 12 to <text, 6 bytes>".to_owned(),
            fields: vec![
                Field {
                    name: "bytes".to_owned(),
                    value: Shown::Value("12".to_owned()),
                },
                Field {
                    name: "to".to_owned(),
                    value: Shown::Hidden("<text, 6 bytes>".to_owned()),
                },
                Field {
                    name: "queue".to_owned(),
                    value: Shown::Value("Slow".to_owned()),
                },
            ],
            thread: "main".to_owned(),
            trace: Some(TraceId([7; 16])),
            span: None,
            parent: None,
            elapsed: None,
            repeats: None,
        }
    }

    fn passes(about: &About) -> bool {
        Filter::new(about).line(&line())
    }

    fn field(name: &str, value: &str) -> About {
        About {
            fields: vec![FieldIs {
                name: name.to_owned(),
                value: value.to_owned(),
            }],
            ..About::default()
        }
    }

    fn text(text: &str) -> About {
        About {
            text: Some(text.to_owned()),
            ..About::default()
        }
    }

    #[test]
    fn the_default_passes_every_line() {
        assert!(passes(&About::default()), "nothing asked");
    }

    #[test]
    fn a_target_matches_whole_path_parts() {
        assert!(under("mail", "mail"), "the target itself");
        assert!(under("mail::send", "mail"), "a module in it");
        assert!(under("mail::send", "mail::"), "a prefix that ends in its separator");
        assert!(under("mail", ""), "an empty prefix is every target");
        assert!(!under("mailer", "mail"), "another name that begins alike");
        assert!(!under("mail", "mail::send"), "the module around it");
    }

    #[test]
    fn a_level_passes_itself_and_the_more_important() {
        let up_to = |level| About {
            level: Some(level),
            ..About::default()
        };
        assert!(!passes(&up_to(Level::Error)), "a warning is less important");
        assert!(passes(&up_to(Level::Warn)), "its own level");
        assert!(passes(&up_to(Level::Trace)), "a more verbose level");
    }

    #[test]
    fn a_unit_matches_whole() {
        let filter = Filter::new(&About {
            units: vec!["backupd".to_owned(), "mailer".to_owned()],
            ..About::default()
        });
        assert!(filter.unit("mailer"), "one of the units");
        assert!(!filter.unit("mail"), "a part of a unit's name");
        assert!(filter.line(&line()), "a line of the unit");
    }

    #[test]
    fn a_shown_field_matches_by_its_whole_value() {
        assert!(passes(&field("bytes", "12")), "its value");
        assert!(!passes(&field("bytes", "1")), "a part of its value");
        assert!(!passes(&field("absent", "12")), "a field it lacks");
    }

    #[test]
    fn a_hidden_value_matches_nothing() {
        assert!(!passes(&field("to", "<text, 6 bytes>")), "its shape is no value");
        assert!(!passes(&text("6 bytes")), "its shape is no text of the message");
        assert!(!passes(&text("to <")), "nor is a part of it");
        assert!(passes(&text("sent 12 to")), "the text before it is");
    }

    #[test]
    fn text_ignores_case_in_the_message_and_the_fields() {
        assert!(passes(&text("SENT")), "the message");
        assert!(passes(&text("slow")), "a field the message lacks");
        assert!(passes(&text("")), "no text");
        assert!(!passes(&text("failed")), "neither holds it");
    }

    #[test]
    fn a_trace_matches_its_own_lines_only() {
        let trace = |byte| About {
            trace: Some(TraceId([byte; 16])),
            ..About::default()
        };
        assert!(passes(&trace(7)), "its trace");
        assert!(!passes(&trace(8)), "another trace");
        assert!(!Filter::new(&trace(7)).trace(None), "a line without a trace");
    }
}
