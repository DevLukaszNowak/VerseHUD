use serde_json::{json, Value};

pub fn group(runs: &[Value]) -> Value {
    let mut fields = json!({});
    if let Some(keys) = runs.first().and_then(|r| r["metrics"].as_object()) {
        for key in keys.keys() {
            let values: Vec<_> = runs
                .iter()
                .filter_map(|r| r["metrics"][key].as_f64())
                .collect();
            let n = values.len();
            if n == 0 {
                fields[key] = Value::Null;
                continue;
            }
            let mean = values.iter().sum::<f64>() / n as f64;
            let cv = (n > 1 && mean != 0.).then(|| {
                (values.iter().map(|x| (x - mean).powi(2)).sum::<f64>() / (n - 1) as f64).sqrt()
                    / mean.abs()
            });
            fields[key] = json!({"n":n,"mean":mean,"cv":cv,
                "min":values.iter().copied().reduce(f64::min),"max":values.iter().copied().reduce(f64::max)});
        }
    }
    let software = runs
        .iter()
        .any(|r| r["meta"]["system"]["software_rendering"] == true);
    json!({"runs":runs.len(),"metrics":fields,"software_rendering":software})
}

pub fn compare(left: &[Value], right: &[Value]) -> Value {
    let a = group(left);
    let b = group(right);
    let mut changes = json!({});
    for (key, x) in a["metrics"].as_object().unwrap() {
        let y = &b["metrics"][key];
        let mut pct = None;
        let mut confident = false;
        if let (Some(base), Some(other)) = (x["mean"].as_f64(), y["mean"].as_f64()) {
            pct = (base != 0.).then(|| 100. * (other - base) / base);
            confident = x["n"].as_u64() >= Some(3)
                && y["n"].as_u64() >= Some(3)
                && (x["max"].as_f64() < y["min"].as_f64() || y["max"].as_f64() < x["min"].as_f64());
        }
        changes[key] = json!({"difference_pct":pct,"confident":confident});
    }
    json!({"schema":1,"a":a,"b":b,"changes":changes})
}
