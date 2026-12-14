//! Tiny condition language for `if:` on steps.
//!
//! Grammar: `[!]operand [op literal]` where operand is `prev.ok`, `prev.exit`,
//! `steps.<n>.ok|exit` (1-based) or `inputs.<id>`, op is one of `== != > < >= <=`,
//! and literal is a number, true/false, or a (optionally quoted) string.
use serde_json::Value;
use std::collections::BTreeMap;

#[derive(Debug, Clone, PartialEq)]
pub struct Cond {
    pub negate: bool,
    pub operand: String,
    pub op: Option<String>,
    pub literal: Option<String>,
}

pub fn parse(s: &str) -> Result<Cond, String> {
    let s = s.trim();
    let (negate, rest) = match s.strip_prefix('!') {
        Some(r) => (true, r.trim()),
        None => (false, s),
    };
    for op in ["==", "!=", ">=", "<=", ">", "<"] {
        if let Some((l, r)) = rest.split_once(op) {
            let l = l.trim();
            check_operand(l)?;
            let lit = r.trim().trim_matches(|c| c == '"' || c == '\'').to_string();
            return Ok(Cond { negate, operand: l.into(), op: Some(op.into()), literal: Some(lit) });
        }
    }
    check_operand(rest)?;
    Ok(Cond { negate, operand: rest.into(), op: None, literal: None })
}

fn check_operand(o: &str) -> Result<(), String> {
    let ok = matches!(o, "prev.ok" | "prev.exit")
        || o.strip_prefix("inputs.").map(|x| !x.is_empty()).unwrap_or(false)
        || o.strip_prefix("steps.").map(|x| {
            let p: Vec<&str> = x.split('.').collect();
            p.len() == 2 && p[0].parse::<usize>().is_ok() && (p[1] == "ok" || p[1] == "exit")
        }).unwrap_or(false);
    if ok {
        Ok(())
    } else {
        Err(format!("unknown operand '{o}' (use prev.ok, prev.exit, steps.N.ok, steps.N.exit or inputs.NAME)"))
    }
}

/// Result of an executed step.
#[derive(Debug, Clone, Copy)]
pub struct StepResult {
    pub ok: bool,
    pub exit: i32,
}

pub fn eval(c: &Cond, results: &[StepResult], inputs: &BTreeMap<String, Value>) -> bool {
    let val: Value = if c.operand == "prev.ok" {
        Value::Bool(results.last().map(|r| r.ok).unwrap_or(true))
    } else if c.operand == "prev.exit" {
        Value::from(results.last().map(|r| r.exit).unwrap_or(0))
    } else if let Some(rest) = c.operand.strip_prefix("steps.") {
        let p: Vec<&str> = rest.split('.').collect();
        let r = p[0].parse::<usize>().ok().and_then(|n| results.get(n.wrapping_sub(1))).copied();
        match (p[1], r) {
            ("ok", Some(r)) => Value::Bool(r.ok),
            ("exit", Some(r)) => Value::from(r.exit),
            _ => Value::Null,
        }
    } else if let Some(id) = c.operand.strip_prefix("inputs.") {
        inputs.get(id).cloned().unwrap_or(Value::Null)
    } else {
        Value::Null
    };
    let res = match (&c.op, &c.literal) {
        (None, _) => truthy(&val),
        (Some(op), Some(lit)) => compare(&val, op, lit),
        _ => false,
    };
    res != c.negate
}

fn truthy(v: &Value) -> bool {
    match v {
        Value::Null => false,
        Value::Bool(b) => *b,
        Value::Number(n) => n.as_f64().map(|f| f != 0.0).unwrap_or(false),
        Value::String(s) => !s.is_empty() && s != "false" && s != "0",
        _ => true,
    }
}

fn compare(v: &Value, op: &str, lit: &str) -> bool {
    let as_num = |v: &Value| match v {
        Value::Number(n) => n.as_f64(),
        Value::String(s) => s.parse().ok(),
        Value::Bool(b) => Some(if *b { 1.0 } else { 0.0 }),
        _ => None,
    };
    let lit_num = match lit {
        "true" => Some(1.0),
        "false" => Some(0.0),
        _ => lit.parse::<f64>().ok(),
    };
    if let (Some(a), Some(b)) = (as_num(v), lit_num) {
        return match op {
            "==" => a == b,
            "!=" => a != b,
            ">" => a > b,
            "<" => a < b,
            ">=" => a >= b,
            "<=" => a <= b,
            _ => false,
        };
    }
    let s = match v {
        Value::String(s) => s.clone(),
        Value::Null => String::new(),
        other => other.to_string(),
    };
    match op {
        "==" => s == lit,
        "!=" => s != lit,
        ">" => s.as_str() > lit,
        "<" => s.as_str() < lit,
        ">=" => s.as_str() >= lit,
        "<=" => s.as_str() <= lit,
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn conditions() {
        let r = vec![StepResult { ok: true, exit: 0 }, StepResult { ok: false, exit: 3 }];
        let mut inp = BTreeMap::new();
        inp.insert("audio_only".to_string(), Value::Bool(true));
        inp.insert("name".to_string(), Value::String("bob".into()));
        let t = |s: &str| eval(&parse(s).unwrap(), &r, &inp);
        assert!(!t("prev.ok"));
        assert!(t("!prev.ok"));
        assert!(t("prev.exit == 3"));
        assert!(t("steps.1.ok"));
        assert!(t("steps.2.exit >= 2"));
        assert!(t("inputs.audio_only == true"));
        assert!(t("inputs.audio_only"));
        assert!(t("inputs.name == 'bob'"));
        assert!(!t("inputs.missing"));
        assert!(parse("rm -rf /").is_err());
    }
}
