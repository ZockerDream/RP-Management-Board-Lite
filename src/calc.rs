//! Rechenregeln für Geld und Termine ohne Datenbank: Beträge in Cent, Wiederholungen, Zinsen und Wochenprognose.
//! Entspricht `periods.js`, `interest.js` und `forecast.js` des großen Boards. Nie mit Gleitkommazahlen rechnen.

use std::collections::HashMap;

use chrono::{Datelike, Days, Months, NaiveDate};

pub type Cents = i128;

/* ---------- Beträge und Daten ---------- */

/// `"1234.56"` in Cent; weitere Nachkommastellen werden kaufmännisch gerundet.
pub fn cents(text: &str) -> Option<Cents> {
    let (negative, text) = match text.trim().strip_prefix('-') {
        Some(rest) => (true, rest),
        None => (false, text.trim()),
    };
    let (whole, fraction) = text.split_once('.').unwrap_or((text, ""));
    if (whole.is_empty() && fraction.is_empty()) || whole.len() > 20 || !whole.chars().chain(fraction.chars()).all(|c| c.is_ascii_digit()) {
        return None;
    }
    let digit = |i: usize| fraction.as_bytes().get(i).map_or(0, |b| i128::from(b - b'0'));
    let value = if whole.is_empty() { 0 } else { whole.parse::<i128>().ok()? * 100 } + digit(0) * 10 + digit(1) + i128::from(digit(2) >= 5);
    Some(if negative { -value } else { value })
}

pub fn money(value: Cents) -> String {
    let abs = value.unsigned_abs();
    format!("{}{}.{:02}", if value < 0 { "-" } else { "" }, abs / 100, abs % 100)
}

/// Nur `JJJJ-MM-TT` mit einem Tag, den es gibt.
pub fn date(text: &str) -> Option<NaiveDate> {
    let shape = text.len() == 10 && text.bytes().enumerate().all(|(i, b)| if i == 4 || i == 7 { b == b'-' } else { b.is_ascii_digit() });
    let parsed = shape.then(|| NaiveDate::parse_from_str(text, "%Y-%m-%d").ok())??;
    (1900..=2200).contains(&parsed.year()).then_some(parsed)
}

pub fn plus(day: NaiveDate, days: i64) -> NaiveDate {
    if days >= 0 { day + Days::new(days as u64) } else { day - Days::new(days.unsigned_abs()) }
}

/* ---------- Wiederholungen ---------- */

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Frequency {
    Daily,
    Weekly,
    Monthly,
    Yearly,
}

impl Frequency {
    /// „custom“ zählt wie im großen Board in Tagen.
    pub fn parse(text: &str) -> Option<Self> {
        match text {
            "daily" | "custom" => Some(Self::Daily),
            "weekly" => Some(Self::Weekly),
            "monthly" => Some(Self::Monthly),
            "yearly" => Some(Self::Yearly),
            _ => None,
        }
    }
}

/// n-te Wiederholung ab dem Start. Immer vom Start aus gerechnet, sonst wandert der 31. auf den 28.
pub fn occurrence(start: NaiveDate, frequency: Frequency, interval: u32, n: u32) -> Option<NaiveDate> {
    let steps = u64::from(interval.max(1)) * u64::from(n);
    match frequency {
        Frequency::Daily => start.checked_add_days(Days::new(steps)),
        Frequency::Weekly => start.checked_add_days(Days::new(steps.checked_mul(7)?)),
        Frequency::Monthly => start.checked_add_months(Months::new(u32::try_from(steps).ok()?)),
        Frequency::Yearly => start.checked_add_months(Months::new(u32::try_from(steps.checked_mul(12)?).ok()?)),
    }
}

/// Nummer der ersten Wiederholung ab `from`, ohne alle davor abzuzählen.
pub fn first_index(start: NaiveDate, frequency: Frequency, interval: u32, from: NaiveDate) -> u32 {
    if from <= start {
        return 0;
    }
    let interval = i64::from(interval.max(1));
    let span = match frequency {
        Frequency::Daily => (from - start).num_days() / interval,
        Frequency::Weekly => (from - start).num_days() / (7 * interval),
        Frequency::Monthly | Frequency::Yearly => {
            let months = i64::from(from.year() - start.year()) * 12 + i64::from(from.month()) - i64::from(start.month());
            months / (interval * if frequency == Frequency::Yearly { 12 } else { 1 })
        }
    };
    let mut n = u32::try_from((span - 1).max(0)).unwrap_or(u32::MAX - 2);
    while occurrence(start, frequency, interval as u32, n).is_some_and(|d| d < from) {
        n += 1;
    }
    n
}

/// Termine einer Wiederholung zwischen `from` und `to` (beide einschließlich), höchstens `limit` Stück.
pub fn occurrences(
    start: NaiveDate,
    frequency: Frequency,
    interval: u32,
    from: NaiveDate,
    to: NaiveDate,
    limit: usize,
) -> Vec<NaiveDate> {
    (first_index(start, frequency, interval, from)..)
        .map_while(|n| occurrence(start, frequency, interval, n))
        .take_while(|d| *d <= to)
        .take(limit)
        .collect()
}

/* ---------- Zinsen ---------- */

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Period {
    Daily,
    Weekly,
    Monthly,
    Yearly,
}

impl Period {
    pub fn parse(text: &str) -> Option<Self> {
        match text {
            "daily" => Some(Self::Daily),
            "weekly" => Some(Self::Weekly),
            "monthly" => Some(Self::Monthly),
            "yearly" => Some(Self::Yearly),
            _ => None,
        }
    }

    pub fn text(self) -> &'static str {
        match self {
            Self::Daily => "pro Tag",
            Self::Weekly => "pro Woche",
            Self::Monthly => "pro Monat",
            Self::Yearly => "pro Jahr",
        }
    }

    /// Zeitraum, in dem ein Tag liegt (Wochen von Montag bis Sonntag).
    pub fn around(self, day: NaiveDate) -> (NaiveDate, NaiveDate) {
        match self {
            Self::Daily => (day, day),
            Self::Weekly => {
                let start = week_of(day, 1).0;
                (start, plus(start, 6))
            }
            Self::Monthly => {
                let start = day.with_day(1).unwrap_or(day);
                (start, plus(start + Months::new(1), -1))
            }
            Self::Yearly => (
                NaiveDate::from_ymd_opt(day.year(), 1, 1).unwrap_or(day),
                NaiveDate::from_ymd_opt(day.year(), 12, 31).unwrap_or(day),
            ),
        }
    }
}

/// Zinssatz `"1.5"` in Zehntausendstel Prozent (15000).
pub fn rate_units(text: &str) -> Option<i128> {
    let (whole, fraction) = text.trim().split_once('.').unwrap_or((text.trim(), ""));
    if whole.is_empty() || whole.len() > 9 || !whole.chars().chain(fraction.chars()).all(|c| c.is_ascii_digit()) {
        return None;
    }
    let fraction: String = fraction.chars().chain("0000".chars()).take(4).collect();
    Some(whole.parse::<i128>().ok()? * 10_000 + fraction.parse::<i128>().ok()?)
}

/// Kaufmännisch gerundete Division für nicht negative Werte.
fn div_round(numerator: i128, denominator: i128) -> i128 {
    (2 * numerator + denominator) / (2 * denominator)
}

/// Zinsen eines Zeitraums: Summe der Tagessalden × Satz / Tage des ganzen Zeitraums.
pub fn interest_for(balance_sum: Cents, rate: i128, period_days: i64) -> Cents {
    if balance_sum <= 0 {
        return 0;
    }
    div_round(balance_sum.saturating_mul(rate), 1_000_000 * i128::from(period_days))
}

#[derive(PartialEq, Eq, Debug)]
pub struct Credit {
    pub start: NaiveDate,
    pub end: NaiveDate,
    pub days: i64,
    pub average: Cents,
    pub amount: Cents,
}

pub struct InterestPlan<'a> {
    /// Erster Tag mit Zinsen
    pub since: NaiveDate,
    /// Ende des zuletzt gutgeschriebenen Zeitraums
    pub covered_until: Option<NaiveDate>,
    /// Letzter abgeschlossener Tag (gestern)
    pub last_date: NaiveDate,
    pub period: Period,
    pub rate: i128,
    /// Saldo am Ende des Tages vor dem ersten offenen Tag
    pub opening: Cents,
    /// Saldoänderungen der offenen Tage
    pub deltas: &'a HashMap<NaiveDate, Cents>,
}

impl InterestPlan<'_> {
    pub fn first_open(since: NaiveDate, covered_until: Option<NaiveDate>) -> NaiveDate {
        covered_until.filter(|c| *c >= since).map_or(since, |c| plus(c, 1))
    }

    /// Alle fälligen Gutschriften: nur was bis `last_date` vollständig vorbei ist. Gebuchte Zinsen verzinsen sich mit.
    pub fn credits(&self, max: usize) -> Vec<Credit> {
        let mut from = Self::first_open(self.since, self.covered_until);
        let mut balance = self.opening;
        let mut plan = Vec::new();
        while plan.len() < max {
            let (start, end) = self.period.around(from);
            if end > self.last_date {
                break;
            }
            let mut sum = 0;
            let mut day = from;
            while day <= end {
                balance += self.deltas.get(&day).copied().unwrap_or(0);
                sum += balance.max(0);
                day = plus(day, 1);
            }
            let days = (end - start).num_days() + 1;
            let amount = interest_for(sum, self.rate, days);
            plan.push(Credit { start: from, end, days, average: if sum > 0 { div_round(sum, i128::from(days)) } else { 0 }, amount });
            balance += amount;
            from = plus(end, 1);
        }
        plan
    }
}

/// Ende des laufenden Zeitraums für die Anzeige.
pub fn next_credit(today: NaiveDate, since: NaiveDate, period: Period) -> NaiveDate {
    period.around(since.max(today)).1
}

const MONTHS: [&str; 12] =
    ["Januar", "Februar", "März", "April", "Mai", "Juni", "Juli", "August", "September", "Oktober", "November", "Dezember"];

pub fn interest_title(start: NaiveDate, end: NaiveDate, period: Period) -> String {
    match period {
        Period::Daily => format!("Zinsen {}", end.format("%d.%m.%Y")),
        Period::Weekly => format!("Zinsen {}–{}", start.format("%d.%m."), end.format("%d.%m.%Y")),
        Period::Monthly => format!("Zinsen {} {}", MONTHS[end.month0() as usize], end.year()),
        Period::Yearly => format!("Zinsen {}", end.year()),
    }
}

/* ---------- Wochenprognose ---------- */

pub const HISTORY_WEEKS: i64 = 8;

/// Woche mit dem Wochenstart aus dem Profil: 1 = Montag, 0 = Sonntag.
pub fn week_of(day: NaiveDate, week_start: u32) -> (NaiveDate, NaiveDate) {
    let back = (day.weekday().num_days_from_sunday() + 7 - week_start) % 7;
    let start = plus(day, -i64::from(back));
    (start, plus(start, 6))
}

/// Wochen Erfahrung seit der ersten Buchung, höchstens [`HISTORY_WEEKS`].
pub fn history_weeks(first: Option<NaiveDate>, current_start: NaiveDate, week_start: u32) -> i64 {
    first.map_or(0, |d| ((current_start - week_of(d, week_start).0).num_days() / 7).clamp(0, HISTORY_WEEKS))
}

#[derive(Default, Clone, Copy, PartialEq, Eq, Debug)]
pub struct Parts {
    pub booked: Cents,
    pub planned: Cents,
    pub recurring: Cents,
    pub estimate: Cents,
}

impl Parts {
    pub fn total(self) -> Cents {
        self.booked + self.planned + self.recurring + self.estimate
    }
}

pub struct Week {
    pub start: NaiveDate,
    pub end: NaiveDate,
    pub estimate_days: i64,
    pub income: Parts,
    pub expense: Parts,
}

/// Ein Betrag an einem Tag; `income` unterscheidet Einnahme und Ausgabe.
pub struct Entry {
    pub date: NaiveDate,
    pub income: bool,
    pub amount: Cents,
}

/// Diese und nächste Woche: Gebuchtes, Vorausdatiertes, offene Daueraufträge und für die restlichen Tage der Schnitt
/// der Erfahrungswochen. `history` sind deren Summen ohne Daueraufträge (Einnahmen, Ausgaben).
pub fn forecast(
    today: NaiveDate,
    week_start: u32,
    booked: &[Entry],
    recurring: &[Entry],
    weeks: i64,
    history: (Cents, Cents),
) -> [Week; 2] {
    let current = week_of(today, week_start);
    [current.0, plus(current.0, 7)].map(|start| {
        let end = plus(start, 6);
        let remaining = if start == current.0 { (end - today).num_days().max(0) } else { 7 };
        let parts = |income: bool, past: Cents| {
            let inside = |e: &&Entry| e.income == income && e.date >= start && e.date <= end;
            let sum = |list: &[Entry], test: &dyn Fn(NaiveDate) -> bool| {
                list.iter().filter(inside).filter(|e| test(e.date)).map(|e| e.amount).sum::<Cents>()
            };
            Parts {
                booked: sum(booked, &|d| d <= today),
                planned: sum(booked, &|d| d > today),
                recurring: sum(recurring, &|_| true),
                estimate: if weeks > 0 && past > 0 { div_round(past * i128::from(remaining), i128::from(weeks) * 7) } else { 0 },
            }
        };
        Week { start, end, estimate_days: remaining, income: parts(true, history.0), expense: parts(false, history.1) }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn d(text: &str) -> NaiveDate {
        date(text).unwrap()
    }

    #[test]
    fn betraege_in_cent() {
        for (text, value) in [("1234.56", 123456), ("-0.05", -5), ("100", 10000), ("0.1", 10), ("2.345", 235)] {
            assert_eq!(cents(text), Some(value), "{text}");
        }
        assert_eq!(cents("999999999999.99"), Some(99999999999999));
        assert_eq!(cents("abc"), None);
        assert_eq!(cents("1e3"), None);
        assert_eq!(money(123456), "1234.56");
        assert_eq!(money(-5), "-0.05");
        assert_eq!(rate_units("1.5"), Some(15000));
        assert_eq!(rate_units("0.0125"), Some(125));
        assert_eq!(rate_units("100.0000"), Some(1_000_000));
    }

    #[test]
    fn nur_echte_tage() {
        assert!(date("2028-02-29").is_some());
        for bad in ["2026-02-30", "2026-2-3", "+2026-01-01", "26-01-01", ""] {
            assert!(date(bad).is_none(), "{bad}");
        }
    }

    #[test]
    fn wiederholungen_ohne_tagesdrift() {
        let list = occurrences(d("2026-01-31"), Frequency::Monthly, 1, d("2026-01-01"), d("2026-04-30"), 100);
        assert_eq!(list, [d("2026-01-31"), d("2026-02-28"), d("2026-03-31"), d("2026-04-30")]);
        let custom = occurrences(d("2026-11-09"), Frequency::parse("custom").unwrap(), 5, d("2026-11-09"), d("2026-11-22"), 100);
        assert_eq!(custom, [d("2026-11-09"), d("2026-11-14"), d("2026-11-19")]);
        // Auch nach Jahrzehnten ohne Abzählen und ohne Abbruch
        assert_eq!(occurrences(d("1990-03-01"), Frequency::Daily, 1, d("2026-11-10"), d("2026-11-11"), 10).len(), 2);
        assert_eq!(occurrences(d("2024-02-29"), Frequency::Yearly, 1, d("2027-01-01"), d("2028-12-31"), 10), [d("2027-02-28"), d("2028-02-29")]);
        for frequency in [Frequency::Daily, Frequency::Weekly, Frequency::Monthly, Frequency::Yearly] {
            for interval in [1, 3, 13] {
                for n in [0, 1, 2, 7] {
                    let start = d("2026-01-31");
                    let hit = occurrence(start, frequency, interval, n).unwrap();
                    assert_eq!(first_index(start, frequency, interval, hit), n);
                    assert_eq!(first_index(start, frequency, interval, plus(hit, 1)), n + 1);
                }
            }
        }
    }

    #[test]
    fn zeitraeume() {
        assert_eq!(Period::Weekly.around(d("2026-11-15")), (d("2026-11-09"), d("2026-11-15")));
        assert_eq!(Period::Monthly.around(d("2028-02-10")), (d("2028-02-01"), d("2028-02-29")));
        assert_eq!(Period::Yearly.around(d("2026-11-10")), (d("2026-01-01"), d("2026-12-31")));
        assert_eq!(next_credit(d("2026-11-10"), d("2026-12-05"), Period::Weekly), d("2026-12-06"));
    }

    fn plan(since: &str, covered: Option<&str>, last: &str, period: Period, rate: &str, opening: Cents, deltas: &[(&str, Cents)]) -> Vec<Credit> {
        let deltas: HashMap<NaiveDate, Cents> = deltas.iter().map(|(day, value)| (d(day), *value)).collect();
        InterestPlan {
            since: d(since),
            covered_until: covered.map(d),
            last_date: d(last),
            period,
            rate: rate_units(rate).unwrap(),
            opening,
            deltas: &deltas,
        }
        .credits(4000)
    }

    #[test]
    fn zinsen_auf_den_durchschnittlichen_tagessaldo() {
        assert_eq!(interest_for(100000 * 30, 15000, 30), 1500);
        assert_eq!(interest_for(1000, 500, 1), 1);
        assert_eq!(interest_for(1000, 400, 1), 0);
        assert_eq!(interest_for(-500, 50000, 1), 0);
        let month = plan("2026-11-01", None, "2026-11-30", Period::Monthly, "2", 0, &[("2026-11-01", 100000), ("2026-11-16", 100000)]);
        assert_eq!(month, [Credit { start: d("2026-11-01"), end: d("2026-11-30"), days: 30, average: 150000, amount: 3000 }]);
        assert!(plan("2026-11-01", None, "2026-11-29", Period::Monthly, "2", 100000, &[]).is_empty());
        let half = plan("2026-11-16", None, "2026-11-30", Period::Monthly, "2", 100000, &[]);
        assert_eq!((half[0].start, half[0].amount), (d("2026-11-16"), 1000));
    }

    #[test]
    fn zinseszins_minustage_und_nachholen() {
        let amounts = |list: Vec<Credit>| list.iter().map(|c| c.amount).collect::<Vec<_>>();
        assert_eq!(amounts(plan("2026-11-01", None, "2026-11-03", Period::Daily, "10", 100000, &[])), [10000, 11000, 12100]);
        assert_eq!(amounts(plan("2026-11-01", None, "2026-11-02", Period::Daily, "10", -100000, &[("2026-11-02", 150000)])), [0, 5000]);
        let caught = plan("2026-10-01", Some("2026-10-11"), "2026-10-25", Period::Weekly, "1", 70000, &[]);
        assert_eq!(caught.iter().map(|c| (c.start, c.end)).collect::<Vec<_>>(), [(d("2026-10-12"), d("2026-10-18")), (d("2026-10-19"), d("2026-10-25"))]);
        assert_eq!(caught[0].amount, 700);
        let switched = plan("2026-10-01", Some("2026-10-31"), "2026-11-09", Period::Weekly, "7", 70000, &[]);
        assert_eq!(switched.iter().map(|c| (c.start, c.end, c.days)).collect::<Vec<_>>(), [(d("2026-11-01"), d("2026-11-01"), 7), (d("2026-11-02"), d("2026-11-08"), 7)]);
        assert_eq!(interest_title(d("2026-11-09"), d("2026-11-15"), Period::Weekly), "Zinsen 09.11.–15.11.2026");
        assert_eq!(interest_title(d("2026-11-01"), d("2026-11-30"), Period::Monthly), "Zinsen November 2026");
    }

    #[test]
    fn prognose() {
        let entry = |date: &str, income: bool, amount: Cents| Entry { date: d(date), income, amount };
        let booked = [entry("2026-11-09", true, 10000), entry("2026-11-10", false, 4050), entry("2026-11-12", false, 1000), entry("2026-11-17", true, 500)];
        let recurring = [entry("2026-11-13", false, 2000), entry("2026-11-20", false, 2000)];
        let [now, next] = forecast(d("2026-11-10"), 1, &booked, &recurring, 2, (140000, 70000));
        assert_eq!((now.start, now.end, now.estimate_days), (d("2026-11-09"), d("2026-11-15"), 5));
        assert_eq!(now.income, Parts { booked: 10000, planned: 0, recurring: 0, estimate: 50000 });
        assert_eq!(now.expense, Parts { booked: 4050, planned: 1000, recurring: 2000, estimate: 25000 });
        assert_eq!((next.start, next.estimate_days, next.income.total(), next.expense.total()), (d("2026-11-16"), 7, 70500, 37000));
        let [last_day, _] = forecast(d("2026-11-15"), 1, &[], &[], 0, (0, 0));
        assert_eq!((last_day.estimate_days, last_day.income.total()), (0, 0));
        let [_, rounded] = forecast(d("2026-11-10"), 1, &[], &[], 3, (10000, 1));
        assert_eq!((rounded.income.estimate, rounded.expense.estimate), (3333, 0));
        assert_eq!(week_of(d("2026-11-10"), 0), (d("2026-11-08"), d("2026-11-14")));
        assert_eq!(history_weeks(Some(d("2026-11-08")), d("2026-11-09"), 1), 1);
        assert_eq!(history_weeks(Some(d("2025-01-01")), d("2026-11-09"), 1), HISTORY_WEEKS);
        assert_eq!(history_weeks(None, d("2026-11-09"), 1), 0);
    }
}
