//! Hintergrundläufe: fällige Daueraufträge buchen und Zinsen gutschreiben. Sie laufen nur im Server, nie beim Import,
//! und schreiben in eine leere Datenbank nichts (sonst würde der Umzug abgelehnt).

use std::{collections::HashMap, time::Duration};

use chrono::NaiveDate;
use sqlx::PgPool;
use uuid::Uuid;

use crate::{
    calc::{self, Frequency, InterestPlan, Period},
    finance,
};

/// So viele Ausführungen bucht ein Lauf höchstens je Dauerauftrag, der Rest folgt beim nächsten.
const PER_RUN: usize = 1000;

/// Alle 15 Minuten, das erste Mal gleich nach dem Start.
pub fn spawn(pool: PgPool, tz: String) {
    tokio::spawn(async move {
        let mut timer = tokio::time::interval(Duration::from_secs(15 * 60));
        loop {
            timer.tick().await;
            if let Err(err) = run(&pool, &tz).await {
                eprintln!("Hintergrundlauf: {err:#}");
            }
        }
    });
}

async fn run(pool: &PgPool, tz: &str) -> sqlx::Result<()> {
    let today = finance::today(pool, tz).await?;
    // „Kosten automatisch buchen“ ist abgewählt: Objektkosten aus dem großen Board bucht Lite nicht
    let rules: Vec<Uuid> =
        sqlx::query_scalar("SELECT id FROM recurring_rules WHERE active AND source = 'manual' AND next_run <= $1::date")
            .bind(today.to_string())
            .fetch_all(pool)
            .await?;
    for id in rules {
        // Ein fehlerhafter Auftrag hält die anderen nicht auf
        if let Err(err) = book_rule(pool, id, today).await {
            eprintln!("Dauerauftrag {id}: {err}");
        }
    }
    let last = calc::plus(today, -1);
    let accounts: Vec<Uuid> = sqlx::query_scalar(
        "SELECT id FROM budgets WHERE interest_rate IS NOT NULL AND NOT archived AND interest_since <= $1::date",
    )
    .bind(last.to_string())
    .fetch_all(pool)
    .await?;
    for id in accounts {
        if let Err(err) = credit_interest(pool, id, last).await {
            eprintln!("Zinsen für Konto {id}: {err}");
        }
    }
    Ok(())
}

#[derive(sqlx::FromRow)]
struct Due {
    budget_id: Uuid,
    category_id: Option<Uuid>,
    created_by: Option<Uuid>,
    kind: String,
    amount: String,
    name: String,
    frequency: String,
    interval: i32,
    start_date: String,
    end_date: Option<String>,
    next_run: String,
    income_kind: String,
    recipient_budget_id: Option<Uuid>,
}

/// Bucht alles Fällige eines Dauerauftrags und rückt den nächsten Termin vor, beides in einer Transaktion.
pub async fn book_rule(pool: &PgPool, id: Uuid, today: NaiveDate) -> sqlx::Result<()> {
    let mut tx = pool.begin().await?;
    let rule: Option<Due> = sqlx::query_as(
        "SELECT budget_id, category_id, created_by, type AS kind, amount::text AS amount, name, frequency, \"interval\", \
           start_date::text AS start_date, end_date::text AS end_date, next_run::text AS next_run, income_kind, \
           CASE WHEN recipient_status = 'accepted' THEN recipient_budget_id END AS recipient_budget_id \
         FROM recurring_rules WHERE id = $1 AND active AND source = 'manual' AND next_run <= $2::date FOR UPDATE",
    )
    .bind(id)
    .bind(today.to_string())
    .fetch_optional(&mut *tx)
    .await?;
    let Some(rule) = rule else { return Ok(()) };
    let (Some(start), Some(next), Some(frequency)) =
        (calc::date(&rule.start_date), calc::date(&rule.next_run), Frequency::parse(&rule.frequency))
    else {
        return Ok(());
    };
    let interval = rule.interval as u32;
    let end = rule.end_date.as_deref().and_then(calc::date);
    let to = end.map_or(today, |e| e.min(today));
    let mut n = calc::first_index(start, frequency, interval, next.max(start));
    let mut due = calc::occurrence(start, frequency, interval, n);
    let mut booked = 0;
    while let Some(day) = due.filter(|d| *d <= to && booked < PER_RUN) {
        let targets = [(Some(rule.budget_id), rule.category_id), (rule.recipient_budget_id, None)];
        for (budget, category) in targets {
            let Some(budget) = budget else { continue };
            sqlx::query(
                "INSERT INTO transactions (budget_id, category_id, created_by, type, amount, booked_at, title, source, recurring_id, income_kind) \
                 VALUES ($1, $2, $3, $4, $5::numeric, $6::date, $7, 'recurring', $8, $9) ON CONFLICT DO NOTHING",
            )
            .bind(budget)
            .bind(category)
            .bind(rule.created_by)
            .bind(&rule.kind)
            .bind(&rule.amount)
            .bind(day.to_string())
            .bind(&rule.name)
            .bind(id)
            .bind(&rule.income_kind)
            .execute(&mut *tx)
            .await?;
        }
        booked += 1;
        n += 1;
        due = calc::occurrence(start, frequency, interval, n);
    }
    let finished = due.zip(end).is_some_and(|(d, e)| d > e);
    sqlx::query("UPDATE recurring_rules SET next_run = coalesce($2::date, next_run), active = $3 WHERE id = $1")
        .bind(id)
        .bind(due.map(|d| d.to_string()))
        .bind(!finished && due.is_some())
        .execute(&mut *tx)
        .await?;
    tx.commit().await
}

/// Zinsen aller abgeschlossenen Zeiträume bis `last`. `interest_payments` hält je Zeitraum genau eine Zeile, auch ohne
/// Betrag, damit nichts doppelt oder nachträglich neu gerechnet wird.
async fn credit_interest(pool: &PgPool, account: Uuid, last: NaiveDate) -> sqlx::Result<()> {
    const SALDO: &str = "coalesce(sum(CASE type WHEN 'income' THEN amount WHEN 'expense' THEN -amount ELSE 0 END), 0)::text";
    let mut tx = pool.begin().await?;
    let found: Option<(bool, Option<Uuid>, String, String, String, String)> = sqlx::query_as(
        "SELECT type = 'solo', owner_user_id, currency, interest_rate::text, interest_period, interest_since::text FROM budgets \
         WHERE id = $1 AND interest_rate IS NOT NULL AND NOT archived FOR NO KEY UPDATE",
    )
    .bind(account)
    .fetch_optional(&mut *tx)
    .await?;
    let Some((solo, owner, currency, rate_text, period_name, since)) = found else { return Ok(()) };
    let (Some(since), Some(period), Some(rate)) = (calc::date(&since), Period::parse(&period_name), calc::rate_units(&rate_text))
    else {
        return Ok(());
    };
    let covered: Option<String> =
        sqlx::query_scalar("SELECT max(period_end)::text FROM interest_payments WHERE budget_id = $1").bind(account).fetch_one(&mut *tx).await?;
    let covered = covered.as_deref().and_then(calc::date);
    let from = InterestPlan::first_open(since, covered);
    if from > last {
        return Ok(());
    }
    let opening: String = sqlx::query_scalar(sqlx::AssertSqlSafe(format!(
        "SELECT {SALDO} FROM transactions WHERE budget_id = $1 AND booked_at < $2::date"
    )))
    .bind(account)
    .bind(from.to_string())
    .fetch_one(&mut *tx)
    .await?;
    let days: Vec<(String, String)> = sqlx::query_as(sqlx::AssertSqlSafe(format!(
        "SELECT booked_at::text, {SALDO} FROM transactions WHERE budget_id = $1 AND booked_at BETWEEN $2::date AND $3::date \
         GROUP BY booked_at"
    )))
    .bind(account)
    .bind(from.to_string())
    .bind(last.to_string())
    .fetch_all(&mut *tx)
    .await?;
    let deltas: HashMap<NaiveDate, calc::Cents> =
        days.iter().filter_map(|(day, sum)| Some((calc::date(day)?, calc::cents(sum)?))).collect();
    let plan = InterestPlan {
        since,
        covered_until: covered,
        last_date: last,
        period,
        rate,
        opening: calc::cents(&opening).unwrap_or(0),
        deltas: &deltas,
    };
    // Satz ohne überflüssige Nullen und mit Komma, wie im großen Board
    let shown = rate_text.trim_end_matches('0').trim_end_matches('.').replace('.', ",");
    for credit in plan.credits(4000) {
        let reserved: Option<Uuid> = sqlx::query_scalar(
            "INSERT INTO interest_payments (budget_id, period_start, period_end, rate, period, average_balance, amount) \
             VALUES ($1, $2::date, $3::date, $4::numeric, $5, $6::numeric, $7::numeric) \
             ON CONFLICT (budget_id, period_end) DO NOTHING RETURNING id",
        )
        .bind(account)
        .bind(credit.start.to_string())
        .bind(credit.end.to_string())
        .bind(&rate_text)
        .bind(&period_name)
        .bind(calc::money(credit.average))
        .bind(calc::money(credit.amount))
        .fetch_optional(&mut *tx)
        .await?;
        let Some(reserved) = reserved.filter(|_| credit.amount > 0) else { continue };
        let note = format!(
            "{shown} % {} auf durchschnittlich {} {currency} (Tagessaldo {} bis {})",
            period.text(),
            calc::money(credit.average),
            credit.start,
            credit.end
        );
        let booking: Uuid = sqlx::query_scalar(
            "INSERT INTO transactions (budget_id, created_by, type, amount, booked_at, title, note, source) \
             VALUES ($1, $2, 'income', $3::numeric, $4::date, $5, $6, 'interest') RETURNING id",
        )
        .bind(account)
        .bind(owner.filter(|_| solo))
        .bind(calc::money(credit.amount))
        .bind(credit.end.to_string())
        .bind(calc::interest_title(credit.start, credit.end, period))
        .bind(note)
        .fetch_one(&mut *tx)
        .await?;
        sqlx::query("UPDATE interest_payments SET transaction_id = $2 WHERE id = $1")
            .bind(reserved)
            .bind(booking)
            .execute(&mut *tx)
            .await?;
    }
    tx.commit().await
}
