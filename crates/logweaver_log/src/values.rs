//! A record's key-values onto its mark, each into the field its key names.

use log::kv::{self, Key, Value, VisitSource, VisitValue};
use logweaver_marks::{Marker, Text};

use crate::callsites::Made;
use crate::{count_field_lost, count_text_cut};

/// Puts each key-value of `source` into the field of `made` its key names; a key with no field is counted lost.
pub(crate) fn put(mark: &mut Marker, made: &Made, source: &dyn kv::Source) {
    let mut pairs = Pairs {
        mark,
        made,
        next: made.first_kv(),
    };
    // A source that stops with an error leaves the values it gave.
    let _stopped = source.visit(&mut pairs);
}

/// Visits a record's key-values onto its mark.
struct Pairs<'a> {
    mark: &'a mut Marker,
    made: &'a Made,
    /// The field the next key is expected at: keys come in the order the callsite was made with.
    next: u8,
}

impl<'kvs> VisitSource<'kvs> for Pairs<'_> {
    fn visit_pair(&mut self, key: Key<'kvs>, value: Value<'kvs>) -> Result<(), kv::Error> {
        let hint = self.next;
        self.next = self.next.saturating_add(1);
        let Some(field) = self.made.field(key.as_str(), hint) else {
            count_field_lost();
            return Ok(());
        };
        value.visit(Put { mark: self.mark, field })
    }
}

/// One value into one field of a mark.
struct Put<'a> {
    mark: &'a mut Marker,
    field: u8,
}

impl VisitValue<'_> for Put<'_> {
    /// `value` as text, cut at [`logweaver_marks::TEXT_MAX`] bytes.
    fn visit_any(&mut self, value: Value<'_>) -> Result<(), kv::Error> {
        let text = Text::format(format_args!("{value}"));
        if text.is_cut() {
            count_text_cut();
        }
        self.mark.str(self.field, text.as_str());
        Ok(())
    }

    fn visit_null(&mut self) -> Result<(), kv::Error> {
        Ok(())
    }

    fn visit_u64(&mut self, value: u64) -> Result<(), kv::Error> {
        self.mark.u64(self.field, value);
        Ok(())
    }

    fn visit_i64(&mut self, value: i64) -> Result<(), kv::Error> {
        self.mark.i64(self.field, value);
        Ok(())
    }

    fn visit_u128(&mut self, value: u128) -> Result<(), kv::Error> {
        match u64::try_from(value) {
            Ok(fits) => self.visit_u64(fits),
            Err(_wide) => self.visit_any(Value::from_display(&value)),
        }
    }

    fn visit_i128(&mut self, value: i128) -> Result<(), kv::Error> {
        match i64::try_from(value) {
            Ok(fits) => self.visit_i64(fits),
            Err(_wide) => self.visit_any(Value::from_display(&value)),
        }
    }

    fn visit_f64(&mut self, value: f64) -> Result<(), kv::Error> {
        self.mark.f64(self.field, value);
        Ok(())
    }

    fn visit_bool(&mut self, value: bool) -> Result<(), kv::Error> {
        self.mark.bool(self.field, value);
        Ok(())
    }

    fn visit_str(&mut self, value: &str) -> Result<(), kv::Error> {
        self.mark.str(self.field, value);
        Ok(())
    }

    fn visit_char(&mut self, value: char) -> Result<(), kv::Error> {
        let mut buf = [0_u8; 4];
        self.mark.str(self.field, value.encode_utf8(&mut buf));
        Ok(())
    }
}
