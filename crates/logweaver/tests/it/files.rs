//! Cut and keep decisions over pieces at injected times: calendar boundaries in UTC, a fixed offset and a zone with
//! daylight saving time, a wall clock set back, and trims by age, bytes and count (CAP-22).

use std::num::NonZeroU32;

use exact_units::{Bytes, Secs};
use logweaver::files::{
    Cut, CutRule, Keep, KeepRule, Now, Offset, Period, Piece, Tick, TimeZone, Timestamp, Zone, pieces_to_trim,
};

/// Central European time: CET, CEST from the last Sunday of March 02:00 to the last Sunday of October 03:00. In 2026
/// the clocks go forward on 29 March at 01:00 UTC and back on 25 October at 01:00 UTC.
const CET: &str = "CET-1CEST,M3.5.0,M10.5.0/3";

const DAY_SECS: u64 = 86_400;

fn at(time: &str) -> Timestamp {
    time.parse().unwrap()
}

fn cet() -> TimeZone {
    TimeZone::posix(CET).unwrap()
}

/// `now` at wall time `time` in the machine's zone `zone`, the host clock at 0.
fn now_in(time: &str, zone: &TimeZone) -> Now {
    Now {
        wall: at(time),
        host: Tick(0),
        zone: zone.clone(),
    }
}

/// `now` at wall time `time` on a machine in UTC.
fn now(time: &str) -> Now {
    now_in(time, &TimeZone::UTC)
}

/// A piece being written, begun at `first`, of `bytes`, no host times.
fn begun(first: &str, bytes: u64) -> Piece {
    Piece {
        bytes: Bytes::new(bytes),
        wall_first: at(first),
        wall_last: at(first),
        host_began: None,
        host_closed: None,
    }
}

/// A closed piece from `first` to `last`, of `bytes`, closed before the machine's boot.
fn closed(first: &str, last: &str, bytes: u64) -> Piece {
    Piece {
        wall_last: at(last),
        ..begun(first, bytes)
    }
}

fn by_period(period: Period) -> Cut {
    Cut {
        period: Some(period),
        ..Cut::NEVER
    }
}

/// Walks the wall clock through `times` in zone `zone` with `rule`, cutting where it is due. Returns the label under
/// `period` of each piece begun by a cut.
fn walk(rule: &Cut, period: Period, zone: &TimeZone, times: &[&str]) -> Vec<String> {
    let (first, rest) = times.split_first().unwrap();
    let mut piece = begun(first, 0);
    let mut labels = Vec::new();
    for time in rest {
        let now = now_in(time, zone);
        if rule.due(&piece, &now) {
            piece = begun(time, 0);
            labels.push(period.label(now.wall, zone).to_string());
        }
    }
    labels
}

#[test]
fn defaults_cut_a_local_day_at_64_mib_and_keep_everything() {
    let cut = Cut::default();
    assert_eq!(cut.period, Some(Period::Day(Zone::Local)));
    assert_eq!(cut.bytes_max, Some(Bytes::new(64 << 20)));
    assert_eq!(cut.age_max, None);
    assert_eq!(Keep::default(), Keep::EVERYTHING);

    let pieces: Vec<Piece> = (0..400_u64)
        .map(|_| closed("2020-01-01T00:00Z", "2020-01-01T01:00Z", 1 << 30))
        .collect();
    assert_eq!(pieces_to_trim(&Keep::default(), &pieces, &now("2026-12-12T00:00Z")), 0);
}

#[test]
fn a_utc_day_ends_at_utc_midnight() {
    let cut = by_period(Period::Day(Zone::Utc));
    let piece = begun("2026-12-12T08:00Z", 0);
    assert!(!cut.due(&piece, &now("2026-12-12T23:59:59.999999999Z")));
    assert!(cut.due(&piece, &now("2026-12-13T00:00Z")));

    // The machine's zone does not move a UTC day.
    assert!(!cut.due(&piece, &now_in("2026-12-12T23:30Z", &cet())));
}

#[test]
fn a_local_day_ends_at_local_midnight_and_lasts_23_or_25_hours_on_a_change() {
    let cut = by_period(Period::Day(Zone::Local));
    let zone = cet();

    // 12 December: CET, midnight at 23:00 UTC.
    let piece = begun("2026-12-12T08:00Z", 0);
    assert!(!cut.due(&piece, &now_in("2026-12-12T22:59:59Z", &zone)));
    assert!(cut.due(&piece, &now_in("2026-12-12T23:00Z", &zone)));

    // 29 March has 23 hours: from 23:00 UTC the day before to 22:00 UTC.
    let spring = begun("2026-03-28T23:00Z", 0);
    assert!(!cut.due(&spring, &now_in("2026-03-29T21:59:59Z", &zone)));
    assert!(cut.due(&spring, &now_in("2026-03-29T22:00Z", &zone)));

    // 25 October has 25 hours: from 22:00 UTC the day before to 23:00 UTC.
    let autumn = begun("2026-10-24T22:00Z", 0);
    assert!(!cut.due(&autumn, &now_in("2026-10-25T22:59:59Z", &zone)));
    assert!(cut.due(&autumn, &now_in("2026-10-25T23:00Z", &zone)));
}

#[test]
fn a_fixed_offset_month_ends_at_its_own_midnight() {
    let plus_5 = Period::Month(Zone::Fixed(Offset::constant(5)));
    let cut = by_period(plus_5);
    let piece = begun("2026-12-12T00:00Z", 0);
    assert!(!cut.due(&piece, &now("2026-12-31T18:59:59Z")));
    assert!(cut.due(&piece, &now("2026-12-31T19:00Z")));
    assert_eq!(
        plus_5.label(at("2026-12-31T19:00Z"), &TimeZone::UTC).to_string(),
        "2027-01"
    );
}

#[test]
fn a_month_ends_at_the_first_of_the_next() {
    let cut = by_period(Period::Month(Zone::Utc));
    let piece = begun("2026-02-01T00:00Z", 0);
    assert!(!cut.due(&piece, &now("2026-02-28T23:59:59Z")));
    assert!(cut.due(&piece, &now("2026-03-01T00:00Z")));
}

#[test]
fn a_week_begins_on_monday_and_spans_the_new_year() {
    let week = Period::Week(Zone::Utc);
    let cut = by_period(week);

    // 2026-12-08 is a Tuesday, 2026-12-14 a Monday.
    let piece = begun("2026-12-08T10:00Z", 0);
    assert!(!cut.due(&piece, &now("2026-12-13T23:59:59Z")));
    assert!(cut.due(&piece, &now("2026-12-14T00:00Z")));
    assert_eq!(
        week.label(at("2026-12-14T00:00Z"), &TimeZone::UTC).to_string(),
        "2026-W51"
    );

    // ISO week 53 of 2026 runs from Monday 28 December to Sunday 3 January: no cut at the new year.
    let last = begun("2026-12-28T00:00Z", 0);
    assert!(!cut.due(&last, &now("2027-01-01T00:00Z")));
    assert!(!cut.due(&last, &now("2027-01-03T23:59:59Z")));
    assert!(cut.due(&last, &now("2027-01-04T00:00Z")));
    assert_eq!(
        week.label(at("2027-01-01T00:00Z"), &TimeZone::UTC).to_string(),
        "2026-W53"
    );
}

#[test]
fn labels_name_their_period() {
    let time = at("2026-03-07T05:06Z");
    let utc = TimeZone::UTC;
    assert_eq!(Period::Hour(Zone::Utc).label(time, &utc).to_string(), "2026-03-07T05");
    assert_eq!(Period::Day(Zone::Utc).label(time, &utc).to_string(), "2026-03-07");
    assert_eq!(Period::Week(Zone::Utc).label(time, &utc).to_string(), "2026-W10");
    assert_eq!(Period::Month(Zone::Utc).label(time, &utc).to_string(), "2026-03");
    // Local 06:06 CET.
    assert_eq!(
        Period::Hour(Zone::Local).label(time, &cet()).to_string(),
        "2026-03-07T06"
    );
}

#[test]
fn a_clock_set_back_never_cuts_twice_for_one_label() {
    let day = Period::Day(Zone::Utc);
    let times = [
        "2026-12-12T23:59:00Z",
        "2026-12-13T00:00:05Z", // the cut into the 13th
        "2026-12-12T23:59:50Z", // set back by 15 s
        "2026-12-13T00:00:20Z", // the 13th again
        "2026-12-13T12:00Z",
        "2026-12-14T00:00Z",
    ];
    assert_eq!(
        walk(&by_period(day), day, &TimeZone::UTC, &times),
        ["2026-12-13", "2026-12-14"]
    );
}

#[test]
fn an_hour_repeated_by_the_end_of_daylight_saving_is_one_piece() {
    let hour = Period::Hour(Zone::Local);
    let times = [
        "2026-10-24T23:30Z", // 01:30 CEST
        "2026-10-25T00:00Z", // 02:00 CEST
        "2026-10-25T00:30Z", // 02:30 CEST
        "2026-10-25T01:00Z", // 02:00 CET: the hour again
        "2026-10-25T01:30Z", // 02:30 CET
        "2026-10-25T02:00Z", // 03:00 CET
    ];
    assert_eq!(
        walk(&by_period(hour), hour, &cet(), &times),
        ["2026-10-25T02", "2026-10-25T03"]
    );
}

#[test]
fn bytes_and_age_cut_and_any_trigger_cuts() {
    let by_bytes = Cut {
        bytes_max: Some(Bytes::new(1000)),
        ..Cut::NEVER
    };
    let now_ = now("2026-12-12T10:00Z");
    assert!(!by_bytes.due(&begun("2026-12-12T09:00Z", 999), &now_));
    assert!(by_bytes.due(&begun("2026-12-12T09:00Z", 1000), &now_));

    let by_age = Cut {
        age_max: Some(Secs::new(3600)),
        ..Cut::NEVER
    };
    // No host time: the wall clock since the first record.
    assert!(!by_age.due(&begun("2026-12-12T09:00:01Z", 0), &now_));
    assert!(by_age.due(&begun("2026-12-12T09:00Z", 0), &now_));
    // A host time: the host clock decides, whatever the wall clock says.
    let on_host = Piece {
        host_began: Some(Tick(1_000_000_000)),
        ..begun("2026-12-12T00:00Z", 0)
    };
    let host_at = |ns: i64| Now {
        host: Tick(ns),
        ..now_.clone()
    };
    assert!(!by_age.due(&on_host, &host_at(3_600_999_999_999)));
    assert!(by_age.due(&on_host, &host_at(3_601_000_000_000)));

    let any = Cut {
        period: Some(Period::Day(Zone::Utc)),
        bytes_max: Some(Bytes::new(1000)),
        age_max: Some(Secs::new(3600)),
    };
    let fresh = begun("2026-12-12T09:30Z", 10);
    assert!(!any.due(&fresh, &now_));
    assert!(any.due(
        &Piece {
            bytes: Bytes::new(1000),
            ..fresh
        },
        &now_
    ));
    assert!(any.due(&fresh, &now("2026-12-12T10:30Z")));
    assert!(any.due(&fresh, &now("2026-12-13T00:00Z")));
    assert!(!Cut::NEVER.due(
        &Piece {
            bytes: Bytes::new(u64::MAX),
            ..fresh
        },
        &now("2099-01-01T00:00Z")
    ));
}

/// `count` daily pieces of `bytes` each from 1 December 2026; the last is the one being written.
fn days(count: u32, bytes: u64) -> Vec<Piece> {
    (1..=count)
        .map(|day| {
            closed(
                &format!("2026-12-{day:02}T00:00Z"),
                &format!("2026-12-{day:02}T23:59Z"),
                bytes,
            )
        })
        .collect()
}

#[test]
fn keep_by_age_takes_the_pieces_older_than_the_keep_time() {
    let keep = Keep {
        age_max: Some(Secs::new(2 * DAY_SECS)),
        ..Keep::EVERYTHING
    };
    let pieces = days(10, 100);
    // On the 10th at noon, the 1st to the 7th ended more than 2 days ago; the 8th less.
    assert_eq!(pieces_to_trim(&keep, &pieces, &now("2026-12-10T12:00Z")), 7);
    // Exactly at the keep time a piece stays; a nanosecond later it goes.
    assert_eq!(pieces_to_trim(&keep, &pieces, &now("2026-12-03T23:59Z")), 0);
    assert_eq!(
        pieces_to_trim(&keep, &pieces, &now("2026-12-03T23:59:00.000000001Z")),
        1
    );

    // An old piece behind a newer one waits for it: no hole in the chain.
    let mut set_back = pieces.clone();
    set_back.first_mut().unwrap().wall_last = at("2026-12-10T00:00Z");
    assert_eq!(pieces_to_trim(&keep, &set_back, &now("2026-12-10T12:00Z")), 0);
}

#[test]
fn keep_by_age_waits_for_the_host_clock_when_closed_since_boot() {
    let keep = Keep {
        age_max: Some(Secs::new(DAY_SECS)),
        ..Keep::EVERYTHING
    };
    // Closed at host 10 s; the wall clock then stepped a year forward.
    let mut pieces = days(2, 100);
    pieces.first_mut().unwrap().host_closed = Some(Tick(10_000_000_000));
    let ns = |secs: u64| Tick(i64::try_from(secs * 1_000_000_000).unwrap());
    let later = |host: Tick| Now {
        host,
        ..now("2027-12-01T00:00Z")
    };
    assert_eq!(pieces_to_trim(&keep, &pieces, &later(ns(10 + DAY_SECS))), 0);
    assert_eq!(pieces_to_trim(&keep, &pieces, &later(ns(11 + DAY_SECS))), 1);
}

#[test]
fn keep_by_bytes_takes_the_oldest_until_the_total_fits() {
    let keep = Keep {
        bytes_max: Some(Bytes::new(350)),
        ..Keep::EVERYTHING
    };
    let now_ = now("2026-12-10T12:00Z");
    assert_eq!(pieces_to_trim(&keep, &days(10, 100), &now_), 7);
    assert_eq!(pieces_to_trim(&keep, &days(3, 100), &now_), 0);
    // Total exactly at the limit: nothing goes.
    let exact = Keep {
        bytes_max: Some(Bytes::new(300)),
        ..Keep::EVERYTHING
    };
    assert_eq!(pieces_to_trim(&exact, &days(3, 100), &now_), 0);
}

#[test]
fn keep_by_count_takes_the_oldest_past_the_count() {
    let keep = Keep {
        pieces_max: NonZeroU32::new(7),
        ..Keep::EVERYTHING
    };
    let now_ = now("2026-12-10T12:00Z");
    assert_eq!(pieces_to_trim(&keep, &days(10, 100), &now_), 3);
    assert_eq!(pieces_to_trim(&keep, &days(7, 100), &now_), 0);
}

#[test]
fn combined_limits_trim_until_each_holds() {
    let now_ = now("2026-12-10T12:00Z");
    let pieces = days(10, 100);
    let limits = |age: Option<u64>, bytes: Option<u64>, count: Option<u32>| Keep {
        age_max: age.map(|days| Secs::new(days * DAY_SECS)),
        bytes_max: bytes.map(Bytes::new),
        pieces_max: count.and_then(NonZeroU32::new),
    };
    // Age takes 7 (pieces 1 to 7 ended over 2 days ago), bytes 5, count 2: the most wins.
    assert_eq!(pieces_to_trim(&limits(Some(2), Some(500), Some(8)), &pieces, &now_), 7);
    assert_eq!(pieces_to_trim(&limits(Some(5), Some(500), Some(8)), &pieces, &now_), 5);
    assert_eq!(pieces_to_trim(&limits(Some(5), Some(900), Some(2)), &pieces, &now_), 8);
}

#[test]
fn the_piece_being_written_never_goes() {
    let now_ = now("2030-01-01T00:00Z");
    let all = Keep {
        age_max: Some(Secs::new(1)),
        bytes_max: Some(Bytes::new(0)),
        pieces_max: NonZeroU32::new(1),
    };
    assert_eq!(pieces_to_trim(&all, &days(5, 100), &now_), 4);
    assert_eq!(pieces_to_trim(&all, &days(1, 100), &now_), 0);
    assert_eq!(pieces_to_trim(&all, &[], &now_), 0);
}

/// Cuts at every check.
struct EveryPiece;

impl CutRule for EveryPiece {
    fn due(&self, _piece: &Piece, _now: &Now) -> bool {
        true
    }
}

/// Removes every piece it is shown.
struct Greedy;

impl KeepRule for Greedy {
    fn expired(&self, _pieces: &[Piece], _now: &Now) -> usize {
        usize::MAX
    }
}

#[test]
fn custom_rules_take_the_place_of_the_policies() {
    let now_ = now("2026-12-10T12:00Z");
    let cut: Box<dyn CutRule> = Box::new(EveryPiece);
    assert!(cut.due(&begun("2026-12-10T12:00Z", 0), &now_));

    let keep: Box<dyn KeepRule> = Box::new(Greedy);
    assert_eq!(pieces_to_trim(keep.as_ref(), &days(4, 1), &now_), 3);
}
