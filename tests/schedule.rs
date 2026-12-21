use jiff::Timestamp;
use skinholder_cli::{
    config::HOURS,
    schedule::{madrid, next},
};

fn at(text: &str) -> Timestamp {
    text.parse().unwrap()
}

fn next_at(now: &str, hours: &[u8]) -> Option<Timestamp> {
    next(at(now), hours).unwrap()
}

#[test]
fn zero_hours_have_no_next_slot() {
    assert_eq!(next_at("2026-12-21T09:00:00Z", &[]), None);
}

#[test]
fn one_hour_returns_the_same_day_slot_in_winter_time() {
    assert_eq!(
        next_at("2026-12-21T08:00:00Z", &[10]),
        Some(at("2026-12-21T09:00:00Z"))
    );
}

#[test]
fn one_hour_returns_the_same_day_slot_in_summer_time() {
    assert_eq!(
        next_at("2026-07-01T05:00:00Z", &[10]),
        Some(at("2026-07-01T08:00:00Z"))
    );
}

#[test]
fn next_slot_is_strictly_future() {
    assert_eq!(
        next_at("2026-12-21T09:00:00Z", &[10]),
        Some(at("2026-12-22T09:00:00Z"))
    );
    assert_eq!(
        next_at("2026-12-21T08:59:59.999999999Z", &[10]),
        Some(at("2026-12-21T09:00:00Z"))
    );
}

#[test]
fn eight_hours_cover_every_three_hours() {
    let mut now = at("2026-12-21T00:30:00Z");
    let mut slots = Vec::new();

    for _ in 0..9 {
        let slot = next(now, &HOURS).unwrap().unwrap();
        slots.push(madrid(slot).unwrap());
        now = slot;
    }

    assert_eq!(
        slots,
        [
            "21/12/2026 04:00",
            "21/12/2026 07:00",
            "21/12/2026 10:00",
            "21/12/2026 13:00",
            "21/12/2026 16:00",
            "21/12/2026 19:00",
            "21/12/2026 22:00",
            "22/12/2026 01:00",
            "22/12/2026 04:00",
        ]
    );
}

#[test]
fn unsorted_hours_are_ordered_by_time() {
    assert_eq!(
        next_at("2026-12-21T08:00:00Z", &[22, 13, 10]),
        Some(at("2026-12-21T09:00:00Z"))
    );
}

#[test]
fn crosses_madrid_midnight_into_the_next_day() {
    assert_eq!(
        next_at("2026-12-21T22:30:00Z", &[1, 22]),
        Some(at("2026-12-22T00:00:00Z"))
    );
    assert_eq!(
        next_at("2026-12-21T21:00:00Z", &[22]),
        Some(at("2026-12-22T21:00:00Z"))
    );
}

#[test]
fn crosses_the_year_boundary() {
    assert_eq!(
        next_at("2026-12-31T21:30:00Z", &[22]),
        Some(at("2027-01-01T21:00:00Z"))
    );
    assert_eq!(
        next_at("2026-12-31T21:30:00Z", &[1]),
        Some(at("2027-01-01T00:00:00Z"))
    );
    assert_eq!(
        next_at("2026-12-31T23:30:00Z", &[1]),
        Some(at("2027-01-01T00:00:00Z"))
    );
}

#[test]
fn spring_forward_keeps_both_night_slots_two_hours_apart() {
    let first = next_at("2026-03-28T23:30:00Z", &[1, 4]).unwrap();
    let second = next(first, &[1, 4]).unwrap().unwrap();

    assert_eq!(first, at("2026-03-29T00:00:00Z"));
    assert_eq!(second, at("2026-03-29T02:00:00Z"));
    assert_eq!(madrid(first).unwrap(), "29/03/2026 01:00");
    assert_eq!(madrid(second).unwrap(), "29/03/2026 04:00");
    assert_eq!(
        next_at("2026-03-29T00:30:00Z", &[4]),
        Some(at("2026-03-29T02:00:00Z"))
    );
}

#[test]
fn fall_back_keeps_both_night_slots_four_hours_apart() {
    let first = next_at("2026-10-24T22:30:00Z", &[1, 4]).unwrap();
    let second = next(first, &[1, 4]).unwrap().unwrap();

    assert_eq!(first, at("2026-10-24T23:00:00Z"));
    assert_eq!(second, at("2026-10-25T03:00:00Z"));
    assert_eq!(madrid(first).unwrap(), "25/10/2026 01:00");
    assert_eq!(madrid(second).unwrap(), "25/10/2026 04:00");
}

#[test]
fn both_instants_of_the_repeated_hour_lead_to_the_same_slot() {
    assert_eq!(
        next_at("2026-10-25T00:30:00Z", &[4]),
        Some(at("2026-10-25T03:00:00Z"))
    );
    assert_eq!(
        next_at("2026-10-25T01:30:00Z", &[4]),
        Some(at("2026-10-25T03:00:00Z"))
    );
}

#[test]
fn madrid_formats_local_time_across_offsets() {
    assert_eq!(
        madrid(at("2026-12-21T09:02:00Z")).unwrap(),
        "21/12/2026 10:02"
    );
    assert_eq!(
        madrid(at("2026-07-01T10:00:59Z")).unwrap(),
        "01/07/2026 12:00"
    );
    assert_eq!(
        madrid(at("2026-03-29T01:00:00Z")).unwrap(),
        "29/03/2026 03:00"
    );
    assert_eq!(
        madrid(at("2026-10-25T00:30:00Z")).unwrap(),
        "25/10/2026 02:30"
    );
    assert_eq!(
        madrid(at("2026-10-25T01:30:00Z")).unwrap(),
        "25/10/2026 02:30"
    );
}
