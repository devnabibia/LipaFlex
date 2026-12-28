use chrono::{Months, NaiveDate};
use serde::Deserialize;
use serde_json::{json, Value};
use std::io::Read;

// All money is in KES cents.
#[derive(Deserialize)]
struct Req { price: u64, months: u32, fee_bps: u64, income: u64, obligations: u64, start: NaiveDate }

fn quote(r: Req) -> Result<Value, &'static str> {
    if r.price == 0 || r.price > 1_000_000_000 || !(1..=12).contains(&r.months) || r.fee_bps > 5000 {
        return Err("invalid price, months or fee");
    }
    let total = r.price + r.price * r.fee_bps / 10_000;
    let n = r.months as u64;
    let largest = total / n + total % n;
    // Pre-check only: the licensed credit partner makes the final decision.
    let approved = largest.saturating_add(r.obligations) <= r.income / 100 * 40;
    let mut items = Vec::new();
    for i in 1..=r.months {
        let due = r.start.checked_add_months(Months::new(i)).ok_or("bad date")?;
        let amount = if i == r.months { largest } else { total / n };
        items.push(json!({"number": i, "due": due.to_string(), "amount": amount}));
    }
    Ok(json!({"approved": approved, "total": total, "instalments": items}))
}

fn main() {
    let server = tiny_http::Server::http("127.0.0.1:8081").expect("bind");
    for mut request in server.incoming_requests() {
        let mut body = String::new();
        let read = request.as_reader().take(4096).read_to_string(&mut body);
        let result = read.ok()
            .and_then(|_| serde_json::from_str::<Req>(&body).ok())
            .ok_or("bad request")
            .and_then(quote);
        let (code, out) = match result {
            Ok(v) => (200, v),
            Err(e) => (400, json!({"error": e})),
        };
        let _ = request.respond(tiny_http::Response::from_string(out.to_string()).with_status_code(code));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn instalments_add_up() {
        let q = quote(Req { price: 100_000, months: 3, fee_bps: 0, income: 1_000_000, obligations: 0,
            start: "2027-01-31".parse().unwrap() }).unwrap();
        let sum: u64 = q["instalments"].as_array().unwrap().iter().map(|i| i["amount"].as_u64().unwrap()).sum();
        assert_eq!(sum, 100_000);
        assert_eq!(q["instalments"][0]["due"], "2027-02-28");
    }
}
