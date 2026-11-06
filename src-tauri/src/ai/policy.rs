use super::facts::{Fact, Snapshot};
use crate::ai::News;
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::HashSet;

#[derive(Clone, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Claim {
    pub id: String,
    pub kind: String,
    pub title: String,
    pub text: String,
    pub fact_ids: Vec<String>,
    pub evidence: Vec<String>,
    #[serde(default)]
    pub depends_on: Vec<String>,
    #[serde(default)]
    pub limitation: String,
    #[serde(default)]
    pub event_at: Option<String>,
    #[serde(default)]
    pub original_time: Option<String>,
}

pub fn prohibited(s: &str) -> bool {
    [
        "建议买",
        "建议卖",
        "加仓",
        "减仓",
        "止盈",
        "止损",
        "目标价",
        "买入信号",
        "卖出信号",
        "布局",
        "抄底",
        "追涨",
        "恐慌",
        "你应该",
        "适合买",
        "适合卖",
        "等待机会",
        "等待入场",
        "突破后",
        "跌破后",
        "必涨",
        "必跌",
        "将上涨",
        "将下跌",
        "预计上涨",
        "预计下跌",
        "看涨",
        "看跌",
        "仓位过",
        "风险偏好",
        "数据存在缺口",
        "数据有缺口",
        "K线存在缺口",
        "购买频率",
        "持有时长",
        "买贵",
        "买早",
        "投资机会",
        "javascript:",
        "<script",
        "http://",
        "https://",
    ]
    .iter()
    .any(|w| s.contains(w))
}

fn bounded(s: &str, n: usize) -> bool {
    !s.trim().is_empty()
        && s.chars().count() <= n
        && !s.chars().any(|c| c.is_control() && c != '\n')
}

pub fn official(url: &str) -> bool {
    reqwest::Url::parse(url)
        .ok()
        .and_then(|u| u.host_str().map(str::to_owned))
        .is_some_and(|h| {
            [
                "federalreserve.gov",
                "bls.gov",
                "bea.gov",
                "treasury.gov",
                "pbc.gov.cn",
                "stats.gov.cn",
                "ecb.europa.eu",
                "bankofengland.co.uk",
            ]
            .iter()
            .any(|d| h == *d || h.ends_with(&format!(".{d}")))
        })
}

fn placeholders(text: &str, facts: &[Fact]) -> Option<String> {
    let mut rest = text;
    let mut out = String::new();
    while let Some(start) = rest.find("{{") {
        let (prefix, tail) = rest.split_at(start);
        if prefix.chars().any(|c| c.is_numeric()) {
            return None;
        }
        out.push_str(prefix);
        let end = tail.find("}}")?;
        let id = tail[2..end].strip_suffix(".value")?;
        let f = facts.iter().find(|f| f.id == id)?;
        out.push_str(&crate::model::format_price(f.value?));
        rest = &tail[end + 2..];
    }
    if rest.chars().any(|c| c.is_numeric()) || rest.contains("}}") {
        return None;
    }
    out.push_str(rest);
    Some(out)
}

pub fn validate(
    claim: &Claim,
    snapshot: &Snapshot,
    news: &[News],
    accepted_ids: &HashSet<String>,
    watch: bool,
) -> Result<(), &'static str> {
    if !bounded(&claim.id, 32)
        || !claim
            .id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-')
        || !bounded(&claim.title, 24)
        || !bounded(&claim.text, 250)
        || claim.limitation.chars().count() > 200
        || claim.fact_ids.len() > 8
        || claim.evidence.len() > 8
        || claim.depends_on.len() > 8
    {
        return Err("invalid_fields");
    }
    let combined = format!("{} {} {}", claim.title, claim.text, claim.limitation);
    if prohibited(&combined) || combined.contains(['<', '>']) {
        return Err("policy_violation");
    }
    if claim.title.chars().any(|c| c.is_numeric())
        || claim.limitation.chars().any(|c| c.is_numeric())
    {
        return Err("unbound_number");
    }
    if placeholders(&claim.text, &snapshot.facts).is_none() {
        return Err("unbound_number");
    }
    let mut unique = HashSet::new();
    for id in &claim.fact_ids {
        if !unique.insert(id) || !snapshot.facts.iter().any(|f| f.id == *id) {
            return Err("invalid_fact");
        }
    }
    for f in &snapshot.facts {
        if claim.text.contains(&format!("{{{{{}.value}}}}", f.id))
            && !claim.fact_ids.contains(&f.id)
        {
            return Err("uncited_fact");
        }
    }
    if claim
        .depends_on
        .iter()
        .any(|id| id == &claim.id || !accepted_ids.contains(id))
    {
        return Err("invalid_dependency");
    }
    let refs: Option<Vec<_>> = claim
        .evidence
        .iter()
        .map(|id| news.iter().find(|n| n.id == *id))
        .collect();
    let refs = refs.ok_or("invalid_evidence")?;
    if refs.is_empty() {
        return Err("no_evidence");
    }
    if watch {
        if claim.kind != "watch_item"
            || !refs
                .iter()
                .any(|n| official(&n.url) && !n.native_excerpt.is_empty())
        {
            return Err("unverified_watch_source");
        }
        if let Some(date) = &claim.event_at {
            let date = DateTime::parse_from_rfc3339(date).map_err(|_| "invalid_event_time")?;
            let now: DateTime<Utc> = snapshot.as_of.parse().map_err(|_| "invalid_scope")?;
            if date <= now || date > now + chrono::Duration::days(7) {
                return Err("event_out_of_scope");
            }
            let original = claim
                .original_time
                .as_deref()
                .filter(|t| t.len() >= 10 && t.len() <= 80)
                .ok_or("unverified_event_time")?;
            let original_date =
                DateTime::parse_from_rfc3339(original).map_err(|_| "unverified_event_time")?;
            if original_date != date
                || !refs
                    .iter()
                    .any(|n| official(&n.url) && n.native_excerpt.contains(original))
            {
                return Err("unverified_event_time");
            }
        } else if claim.original_time.is_some() {
            return Err("invalid_event_time");
        }
    } else {
        if claim.event_at.is_some() || claim.original_time.is_some() {
            return Err("wrong_section");
        }
        match claim.kind.as_str() {
            "reported_event" | "source_opinion" => {
                if refs
                    .iter()
                    .any(|n| matches!(n.date_status.as_str(), "unknown" | "older_background"))
                {
                    return Err("background_time_only");
                }
                if refs.iter().any(|n| n.native_excerpt.is_empty()) {
                    return Err("no_native_text");
                }
                if ["今天", "今日", "昨日", "昨天", "本周"]
                    .iter()
                    .any(|w| claim.text.contains(w))
                {
                    return Err("unverified_event_time");
                }
            }
            "possible_driver" => {
                // This adapter has no verified event timestamps yet. Source text
                // alone cannot establish event/price ordering.
                return Err("unverified_event_order");
            }
            "background" => {
                if claim.limitation.trim().is_empty() {
                    return Err("missing_limitation");
                }
                if refs.iter().all(|n| n.native_excerpt.is_empty()) && !claim.text.contains("摘要")
                {
                    return Err("unattributed_summary");
                }
                if ["导致", "推动本", "支撑本", "引发本", "造成", "主要驱动"]
                    .iter()
                    .any(|w| claim.text.contains(w))
                {
                    return Err("background_used_as_driver");
                }
            }
            _ => return Err("invalid_kind"),
        }
    }
    Ok(())
}

pub fn display_text(c: &Claim, facts: &[Fact]) -> String {
    placeholders(&c.text, facts).unwrap_or_default()
}

pub fn parse_claims(text: &str) -> Result<Vec<Claim>, &'static str> {
    let v = super::structured::object(text)?;
    let list = v
        .get("claims")
        .and_then(Value::as_array)
        .ok_or("missing_claims")?;
    if list.len() > 8 {
        return Err("too_many_claims");
    }
    // Isolate invalid entries: one bad item must not erase independent valid ones.
    // Ambiguous identities cannot be reviewed safely; reject every occurrence.
    let mut seen = HashSet::new();
    let mut duplicates = HashSet::new();
    for item in list {
        if let Some(id) = item["id"].as_str() {
            if !seen.insert(id) {
                duplicates.insert(id);
            }
        }
    }
    Ok(list
        .iter()
        .filter(|v| v["id"].as_str().is_some_and(|id| !duplicates.contains(id)))
        .filter_map(|v| serde_json::from_value(v.clone()).ok())
        .collect())
}

pub fn reviewed_ids(text: &str, claims: &[Claim]) -> Result<HashSet<String>, &'static str> {
    let v = super::structured::object(text)?;
    let items = v["reviews"].as_array().ok_or("invalid_review")?;
    if items.len() > 16 {
        return Err("invalid_review");
    }
    let mut seen = HashSet::new();
    let mut accepted = HashSet::new();
    let mut duplicated = HashSet::new();
    for r in items {
        let Some(id) = r["id"].as_str() else {
            continue;
        };
        if !seen.insert(id.to_string()) {
            duplicated.insert(id.to_string());
            continue;
        }
        let Some(c) = claims.iter().find(|c| c.id == id) else {
            continue;
        };
        if r["status"] != "supported" {
            continue;
        }
        let refs = r["evidence"].as_array().ok_or("invalid_review_evidence")?;
        if refs.is_empty()
            || refs.iter().any(|v| {
                v.as_str()
                    .is_none_or(|id| !c.evidence.iter().any(|e| e == id))
            })
        {
            continue;
        }
        accepted.insert(id.to_string());
    }
    accepted.retain(|id| !duplicated.contains(id));
    Ok(accepted)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn unknown_or_old_dates_only_support_background_even_with_native_excerpt() {
        let snapshot = Snapshot {
            as_of: "2026-11-06T00:00:00Z".into(),
            focus: "latest".into(),
            facts: vec![],
            limitations: vec![],
            has_holdings: false,
            scope_note: String::new(),
        };
        let mut claim: Claim=serde_json::from_value(serde_json::json!({"id":"C1","kind":"reported_event","title":"背景","text":"报道提到市场背景。","factIds":[],"evidence":["N1"],"limitation":"仅作背景。"})).unwrap();
        for status in ["unknown", "older_background"] {
            let news:News=serde_json::from_value(serde_json::json!({"id":"N1","title":"资料","url":"https://example.com/a","source":"媒体","publishedAt":"","content":"资料摘要","nativeExcerpt":"报道提到市场背景。","dateStatus":status})).unwrap();
            claim.kind = "reported_event".into();
            assert!(validate(&claim, &snapshot, &[news.clone()], &HashSet::new(), false).is_err());
            claim.kind = "background".into();
            assert!(validate(&claim, &snapshot, &[news], &HashSet::new(), false).is_ok());
        }
    }
    #[test]
    fn duplicate_claim_ids_are_all_rejected_without_erasing_independent_claims() {
        let claim = serde_json::json!({"id":"C1","kind":"background","title":"背景","text":"摘要背景","factIds":[],"evidence":["N1"]});
        let mut other = claim.clone();
        other["id"] = "C2".into();
        let text = serde_json::json!({"claims":[claim.clone(),other,claim]}).to_string();
        let claims = parse_claims(&text).unwrap();
        assert_eq!(claims.len(), 1);
        assert_eq!(claims[0].id, "C2");
    }
    #[test]
    fn advice_and_time_overreach_signals() {
        for t in [
            "建议买入",
            "建议卖出",
            "提前布局",
            "抄底",
            "追涨",
            "将上涨",
            "预计下跌",
            "仓位过高",
            "购买频率较高",
            "持有时长较短",
            "数据存在缺口",
            "http://a.invalid",
        ] {
            assert!(prohibited(t), "{t}");
        }
    }
    #[test]
    fn official_identity_not_domain_appearance() {
        for u in [
            "https://bls.gov/a",
            "https://www.bls.gov/a",
            "https://www.pbc.gov.cn/a",
        ] {
            assert!(official(u));
        }
        for u in [
            "https://bls.gov.evil.invalid/",
            "https://evil.invalid/bls.gov",
            "https://federalreserve-gov.invalid",
        ] {
            assert!(!official(u));
        }
    }
    #[test]
    fn missing_and_duplicate_reviews_fail_closed() {
        let c = Claim {
            id: "C1".into(),
            kind: "background".into(),
            title: "背景".into(),
            text: "检索摘要提到相关背景".into(),
            fact_ids: vec![],
            evidence: vec!["N1".into()],
            depends_on: vec![],
            limitation: "仅作背景".into(),
            event_at: None,
            original_time: None,
        };
        for s in [
            r#"{"reviews":[]}"#,
            r#"{"reviews":[{"id":"C1","status":"unsupported","evidence":["N1"]}]}"#,
            r#"{"reviews":[{"id":"C1","status":"supported","evidence":["N99"]}]}"#,
            r#"{"reviews":[{"id":"C1","status":"supported","evidence":["N1"]},{"id":"C1","status":"supported","evidence":["N1"]}]}"#,
        ] {
            assert!(reviewed_ids(s, &[c.clone()]).unwrap().is_empty());
        }
    }
    #[test]
    fn numbers_must_bind_to_known_facts() {
        let f = Fact {
            id: "F1".into(),
            subject: "usd".into(),
            text: "报价".into(),
            value: Some(100.),
            unit: "USD/oz".into(),
            scope: "快照".into(),
        };
        assert_eq!(
            placeholders("报价 {{F1.value}}", &[f.clone()]),
            Some("报价 100".into())
        );
        for s in ["报价 100", "{{F99.value}}", "{{F1.value"] {
            assert!(placeholders(s, &[f.clone()]).is_none(), "{s}");
        }
    }
}
