//! Instalment schedule and affordability pre-check. All money is in KES cents.

use chrono::{Months, NaiveDate};
use serde::Serialize;

pub const FEE_BPS: i64 = 500; // 5% service fee

#[derive(Debug, Serialize)]
pub struct Instalment {
    pub number: i32,
    pub due: NaiveDate,
    pub amount: i64,
}

#[derive(Debug)]
pub struct Quote {
    pub approved: bool,
    pub total: i64,
    pub instalments: Vec<Instalment>,
}

/// Returns `None` for an invalid price, term, fee or amount.
pub fn quote(price: i64, months: i64, fee_bps: i64, income: i64, obligations: i64, start: NaiveDate) -> Option<Quote> {
    if !(1..=1_000_000_000).contains(&price)
        || !(1..=12).contains(&months)
        || !(0..=5000).contains(&fee_bps)
        || income < 0
        || obligations < 0
    {
        return None;
    }
    let total = price + price * fee_bps / 10_000;
    let largest = total / months + total % months;
    // Pre-check only: the licensed credit partner makes the final decision.
    let approved = largest.saturating_add(obligations) <= income / 100 * 40;
    let instalments = (1..=months as i32)
        .map(|number| {
            Some(Instalment {
                number,
                due: start.checked_add_months(Months::new(number as u32))?,
                amount: if i64::from(number) == months { largest } else { total / months },
            })
        })
        .collect::<Option<Vec<_>>>()?;
    Some(Quote { approved, total, instalments })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn instalments_add_up() {
        let q = quote(100_000, 3, 0, 1_000_000, 0, "2027-01-31".parse().unwrap()).unwrap();
        assert_eq!(q.instalments.iter().map(|i| i.amount).sum::<i64>(), 100_000);
        assert_eq!(q.instalments[0].due.to_string(), "2027-02-28");
    }

    #[test]
    fn rejects_bad_input() {
        let d = "2027-01-01".parse().unwrap();
        assert!(quote(0, 3, 500, 0, 0, d).is_none());
        assert!(quote(100, 13, 500, 0, 0, d).is_none());
        assert!(quote(100, 3, 500, -1, 0, d).is_none());
    }
}
