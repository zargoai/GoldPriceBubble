use chrono::{DateTime, Duration, FixedOffset, NaiveDateTime, Timelike, Utc};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::BTreeMap;

#[derive(Clone, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Input {
    pub captured_at: Option<String>,
    pub online: bool,
    pub quotes: Vec<Quote>,
    pub series: Vec<Series>,
    #[serde(default)]
    pub range_start: Option<String>,
    #[serde(default)]
    pub range_end: Option<String>,
}
#[derive(Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Quote {
    pub code: String,
    pub value: f64,
}
#[derive(Clone, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Series {
    pub market: String,
    pub today: Vec<Value>,
    pub recent: Vec<Value>,
    pub fetched_at: Option<String>,
}
#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Fact {
    pub id: String,
    pub subject: String,
    pub text: String,
    pub value: Option<f64>,
    pub unit: String,
    pub scope: String,
}
#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Snapshot {
    pub as_of: String,
    pub focus: String,
    pub facts: Vec<Fact>,
    pub limitations: Vec<String>,
    pub has_holdings: bool,
    pub scope_note: String,
}
#[derive(Clone, Debug)]
struct Bar {
    at: NaiveDateTime,
    o: f64,
    h: f64,
    l: f64,
    c: f64,
}

fn bars(rows: &[Value], now: NaiveDateTime) -> (Vec<Bar>, usize) {
    let mut map: BTreeMap<NaiveDateTime, Option<Bar>> = BTreeMap::new();
    let mut rejected = 0;
    for row in rows {
        let Some(a) = row.as_array().filter(|a| a.len() >= 5) else {
            rejected += 1;
            continue;
        };
        let Some(at) = a[0]
            .as_str()
            .and_then(|s| NaiveDateTime::parse_from_str(s, "%Y-%m-%d %H:%M").ok())
        else {
            rejected += 1;
            continue;
        };
        let nums: Option<Vec<_>> = a[1..5]
            .iter()
            .map(|v| v.as_f64().filter(|v| v.is_finite() && *v > 0.))
            .collect();
        let Some(v) = nums else {
            rejected += 1;
            continue;
        };
        if at > now || v[1] < v[0].max(v[3]) || v[2] > v[0].min(v[3]) || v[1] < v[2] {
            rejected += 1;
            continue;
        }
        let b = Bar {
            at,
            o: v[0],
            h: v[1],
            l: v[2],
            c: v[3],
        };
        if let Some(old) = map.get_mut(&at) {
            if old
                .as_ref()
                .is_some_and(|o| o.o != b.o || o.h != b.h || o.l != b.l || o.c != b.c)
            {
                *old = None;
                rejected += 1;
            }
        } else {
            map.insert(at, Some(b));
        }
    }
    (map.into_values().flatten().collect(), rejected)
}

fn add(s: &mut Snapshot, subject: &str, text: String, value: Option<f64>, unit: &str, scope: &str) {
    s.facts.push(Fact {
        id: format!("F{}", s.facts.len() + 1),
        subject: subject.into(),
        text,
        value,
        unit: unit.into(),
        scope: scope.into(),
    });
}

pub fn build(input: &Input, focus: &str, now: DateTime<Utc>) -> Result<Snapshot, String> {
    if !matches!(focus, "latest" | "week" | "custom") {
        return Err("分析范围无效".into());
    }
    if input.quotes.is_empty()
        || input.quotes.len() > 16
        || input.series.len() > 2
        || serde_json::to_vec(input).map_or(true, |v| v.len() > 128 * 1024)
    {
        return Err("暂无有效行情或输入过大，请刷新行情后重试".into());
    }
    let offset = FixedOffset::east_opt(8 * 3600).unwrap();
    let local = now.with_timezone(&offset).naive_local();
    let day = (if local.hour() < 6 {
        local - Duration::days(1)
    } else {
        local
    })
    .date();
    let start = day.and_hms_opt(6, 0, 0).unwrap();
    let custom = if focus == "custom" {
        let a = input
            .range_start
            .as_deref()
            .and_then(|s| DateTime::parse_from_rfc3339(s).ok())
            .ok_or("请选择有效的开始日期")?;
        let b = input
            .range_end
            .as_deref()
            .and_then(|s| DateTime::parse_from_rfc3339(s).ok())
            .ok_or("请选择有效的结束日期")?;
        if a > b || b > now || now.signed_duration_since(a).num_days() > 366 {
            return Err("阶段范围须在过去一年内，结束时间不晚于现在".into());
        }
        Some((
            a.with_timezone(&offset).naive_local(),
            b.with_timezone(&offset).naive_local(),
        ))
    } else {
        None
    };
    let mut s = Snapshot {
        as_of: now.to_rfc3339(),
        focus: focus.into(),
        facts: Vec::new(),
        limitations: Vec::new(),
        has_holdings: false,
        scope_note: if focus == "latest" {
            "最新可用交易区间为主，近一周可用数据为背景"
        } else {
            "近一周可用数据为主，最新可用交易区间为补充"
        }
        .into(),
    };
    if let Some((a, b)) = custom {
        s.scope_note = format!(
            "阶段回顾：{} 至 {}（北京时间）；只计算实际可用样本，最新区间另作背景",
            a.format("%Y-%m-%d %H:%M"),
            b.format("%Y-%m-%d %H:%M")
        );
    }
    let mut quote_codes = std::collections::HashSet::new();
    for q in &input.quotes {
        if !q.value.is_finite() || q.value <= 0. {
            return Err("报价数值无效".into());
        }
        if !quote_codes.insert(&q.code) {
            return Err("报价品种重复".into());
        }
        let (name, unit) = match q.code.as_str() {
            "hf_XAU" => ("伦敦金参考报价", "USD/oz"),
            "hf_GC" => ("纽约金期货参考报价", "USD/oz"),
            "gds_AUTD" => ("黄金延期参考报价", "CNY/g"),
            "fx_susdcny" => ("美元兑人民币", "CNY/USD"),
            _ => continue,
        };
        add(
            &mut s,
            &q.code,
            format!("{name}：{} {unit}", crate::model::format_price(q.value)),
            Some(q.value),
            unit,
            "客户端报价快照",
        );
    }
    if s.facts.is_empty() {
        return Err("没有支持的黄金参考报价".into());
    }
    let age = input
        .captured_at
        .as_deref()
        .and_then(|v| DateTime::parse_from_rfc3339(v).ok())
        .map(|t| now.signed_duration_since(t).num_seconds());
    s.limitations.push(match age {
        Some(a) if a >= 0 && a <= 15 && input.online => {
            "客户端近期收到行情；接收时间不等于逐品种上游发布时间。".into()
        }
        _ => "报价为客户端最近快照，当前新鲜度未确认，不代表生成时可成交价格。".into(),
    });
    let mut markets = std::collections::HashSet::new();
    for series in &input.series {
        if !matches!(series.market.as_str(), "usd" | "cny")
            || !markets.insert(&series.market)
            || series.today.len() > 500
            || series.recent.len() > 240
        {
            return Err("K 线序列范围无效".into());
        }
        let (today, bad_today) = bars(&series.today, local - Duration::minutes(5));
        let (recent, bad_recent) = bars(&series.recent, local - Duration::hours(1));
        let current: Vec<_> = today.iter().filter(|b| b.at >= start).cloned().collect();
        let selected = if current.len() >= 2 {
            current
        } else {
            // Do not mix five-minute and hourly bars into the same window.
            let mut prior: Vec<_> = today.iter().filter(|b| b.at < start).cloned().collect();
            if prior.len() < 2 {
                prior = recent.iter().filter(|b| b.at < start).cloned().collect();
            }
            if let Some(last) = prior.last() {
                let key = (last.at - Duration::hours(6)).date();
                prior
                    .iter()
                    .filter(|b| (b.at - Duration::hours(6)).date() == key)
                    .cloned()
                    .collect()
            } else {
                Vec::new()
            }
        };
        let label = if series.market == "usd" {
            "美元黄金 K 线"
        } else {
            "人民币黄金 K 线"
        };
        let unit = if series.market == "usd" {
            "USD/oz"
        } else {
            "CNY/g"
        };
        let week: Vec<_> = recent
            .into_iter()
            .filter(|b| {
                if let Some((a, z)) = custom {
                    b.at >= a && b.at <= z
                } else {
                    b.at >= local - Duration::days(7)
                }
            })
            .collect();
        for (name, window) in [
            ("最新可用区间", selected),
            (
                if custom.is_some() {
                    "选定阶段的可用区间"
                } else {
                    "近一周可用区间"
                },
                week,
            ),
        ] {
            if window.len() < 2 {
                s.limitations
                    .push(format!("{label}的{name}样本不足，未计算该区间变化。"));
                continue;
            }
            let first = &window[0];
            let last = window.last().unwrap();
            let pct = (last.c / first.o - 1.) * 100.;
            let high = window.iter().map(|b| b.h).fold(f64::NEG_INFINITY, f64::max);
            let low = window.iter().map(|b| b.l).fold(f64::INFINITY, f64::min);
            let scope = format!(
                "{} 至 {}（北京时间，{} 个可用样本）",
                first.at.format("%m-%d %H:%M"),
                last.at.format("%m-%d %H:%M"),
                window.len()
            );
            add(&mut s,&series.market,format!("{label}{name}：首个可用开盘 {}，末个可用收盘 {} {unit}，区间变化 {pct:+.2}%；高 {}，低 {} {unit}。",crate::model::format_price(first.o),crate::model::format_price(last.c),crate::model::format_price(high),crate::model::format_price(low)),Some(pct),"%",&scope);
        }
        if bad_today + bad_recent > 0 {
            s.limitations.push(format!(
                "{label}有 {} 条格式/数值/冲突记录未参与计算，未据此推断整段采集缺失。",
                bad_today + bad_recent
            ));
        }
        if let Some(last) = today.last() {
            s.limitations.push(format!("{label}最后可用已结束样本标签为 {}；文件发布与本地缓存可能滞后，平价区间可能压缩，不能仅按条数或时间间隔认定缺失。",last.at.format("%m-%d %H:%M")));
        }
    }
    s.limitations.push("区间变化相对首个可用开盘，不是相对正式昨收；压缩数据未提供完整采集覆盖元数据，本次不判定存在采集缺口。".into());
    Ok(s)
}

pub fn holdings(s: &mut Snapshot, warehouses: &[crate::model::Warehouse], confirmed_cost: bool) {
    let mut rows: Vec<_> = warehouses.iter().collect();
    rows.sort_by(|a, b| a.id.cmp(&b.id));
    let count = rows.len();
    for (i, w) in rows.into_iter().take(12).enumerate() {
        if !w.total_grams.is_finite() || w.total_grams <= 0. {
            continue;
        }
        s.has_holdings = true;
        let subject = format!("仓库 {}", i + 1);
        add(s,&subject,format!("{subject}已录入持仓 {} g；每克参考价每变动 1 元，参考估值同向变动 {} 元（数量不变）。",crate::model::format_price(w.total_grams),crate::model::format_price(w.total_grams)),Some(w.total_grams),"g","当前录入持仓，不代表购买时间");
        let reference = s
            .facts
            .iter()
            .find(|f| f.subject == w.ref_price && f.unit == "CNY/g")
            .and_then(|f| f.value);
        if let Some(price) = reference {
            let value = crate::model::round_money(w.total_grams * price);
            if value.is_finite() {
                add(
                    s,
                    &subject,
                    format!(
                        "{subject}按匹配参考报价估值 {} 元；不等于实际回购所得。",
                        crate::model::format_price(value)
                    ),
                    Some(value),
                    "CNY",
                    "本次参考报价快照",
                );
            }
            if confirmed_cost {
                if let Some(pnl) = w.pnl(Some(price)).filter(|v| v.is_finite()) {
                    add(s,&subject,format!("{subject}净投入模型账面盈亏 {} 元，非已实现收益；不计算净投入为零或为负时的收益率。",crate::model::format_price(pnl)),Some(pnl),"CNY","确认净投入口径及匹配参考报价");
                }
            }
        } else {
            s.limitations.push(format!(
                "{subject}当前参考品种未包含在本次已验证报价中，未使用其他品种替代估值或计算盈亏。"
            ));
        }
        if confirmed_cost {
            add(s,&subject,format!("{subject}已确认按净投入口径录入的成本金额 {} 元，允许为负，不等于平均买入总额。",crate::model::format_price(w.total_cost)),Some(w.total_cost),"CNY","用户确认成本口径，非平台核验");
        }
    }
    if count > 12 {
        s.limitations.push(format!(
            "本次最多覆盖 12 个仓库，当前共有 {count} 个；未覆盖全部持仓。"
        ));
    }
    s.limitations.push("记录自动时间仅作为录入时间，历史记录未纳入分析或发送；不分析购买频率、购买时机或持有期收益。参考估值不等于实际回购所得，未确认费用与价差。".into());
    if !confirmed_cost {
        s.limitations
            .push("本次未确认成本字段口径，不计算成本相关盈亏。".into());
    }
}

pub fn public_facts(s: &Snapshot) -> Value {
    json!(s
        .facts
        .iter()
        .filter(|f| !f.subject.starts_with("仓库"))
        .collect::<Vec<_>>())
}

#[cfg(test)]
mod tests {
    use super::*;
    fn now() -> DateTime<Utc> {
        "2026-11-06T04:00:00Z".parse().unwrap()
    }
    fn input() -> Input {
        Input {
            captured_at: Some(now().to_rfc3339()),
            online: true,
            quotes: vec![Quote {
                code: "hf_XAU".into(),
                value: 100.,
            }],
            series: vec![],
            range_start: None,
            range_end: None,
        }
    }
    #[test]
    fn quote_only_never_claims_missing_bars() {
        let s = build(&input(), "latest", now()).unwrap();
        assert_eq!(s.facts.len(), 1);
        assert!(!s.limitations.iter().any(|l| l.contains("数据存在缺口")));
    }
    #[test]
    fn validates_ohlc_and_conflicting_duplicates() {
        let t = now().naive_utc() + Duration::hours(8);
        for row in [
            json!(["2026-11-06 07:00", 100, 90, 80, 100]),
            json!(["2026-11-07 07:00", 100, 110, 90, 105]),
            json!(["wrong", 1, 2, 1, 2]),
            json!(["2026-11-06 07:00", 0, 2, 1, 2]),
        ] {
            assert!(bars(&[row], t).0.is_empty());
        }
        let rows = vec![
            json!(["2026-11-06 07:00", 100, 110, 90, 105]),
            json!(["2026-11-06 07:00", 101, 110, 90, 105]),
        ];
        assert!(bars(&rows, t).0.is_empty());
    }
    #[test]
    fn compressed_intervals_do_not_trigger_gap_claim() {
        let mut i = input();
        i.series.push(Series {
            market: "usd".into(),
            today: vec![
                json!(["2026-11-06 07:00", 100, 100, 100, 100]),
                json!(["2026-11-06 09:00", 100, 105, 100, 105]),
            ],
            recent: vec![],
            fetched_at: None,
        });
        let s = build(&i, "latest", now()).unwrap();
        assert!(s.facts.iter().any(|f| f.value == Some(5.000000000000004)));
        assert!(!s.limitations.iter().any(|l| l.contains("数据存在缺口")));
    }
    #[test]
    fn no_history_or_names_in_holding_context() {
        let w = crate::model::Warehouse::new("私人名字".into(), "gold".into(), 2., 100.).unwrap();
        let mut s = build(&input(), "latest", now()).unwrap();
        holdings(&mut s, &[w], false);
        let text = serde_json::to_string(&s).unwrap();
        assert!(!text.contains("私人名字"));
        assert!(!text.contains("timestamp"));
        assert!(!s.facts.iter().any(|f| f.unit == "CNY"));
        assert!(s.has_holdings);
    }
    #[test]
    fn bad_scope_duplicate_quotes_and_bounds_rejected() {
        assert!(build(&input(), "bad", now()).is_err());
        let mut i = input();
        i.quotes.push(i.quotes[0].clone());
        assert!(build(&i, "latest", now()).is_err());
        for v in [0., -1., f64::INFINITY, f64::NAN] {
            let mut i = input();
            i.quotes[0].value = v;
            assert!(build(&i, "latest", now()).is_err());
        }
    }
    #[test]
    fn confirmed_cost_uses_matching_quote_and_existing_net_investment_model() {
        let mut i = input();
        i.quotes.push(Quote {
            code: "gds_AUTD".into(),
            value: 600.,
        });
        let w = crate::model::Warehouse::new("私密".into(), "gds_AUTD".into(), 2., 1000.).unwrap();
        let mut unconfirmed = build(&i, "latest", now()).unwrap();
        holdings(&mut unconfirmed, &[w.clone()], false);
        assert!(!unconfirmed
            .facts
            .iter()
            .any(|f| f.text.contains("账面盈亏")));
        let mut confirmed = build(&i, "latest", now()).unwrap();
        holdings(&mut confirmed, &[w], true);
        assert!(confirmed
            .facts
            .iter()
            .any(|f| f.text.contains("账面盈亏") && f.value == Some(200.)));
        assert!(!public_facts(&confirmed).to_string().contains("仓库"));
    }
    #[test]
    fn custom_range_does_not_use_samples_outside_selected_dates() {
        let mut i = input();
        i.range_start = Some("2026-11-04T00:00:00+08:00".into());
        i.range_end = Some("2026-11-04T23:59:59+08:00".into());
        i.series.push(Series {
            market: "usd".into(),
            today: vec![],
            recent: vec![
                json!(["2026-11-03 07:00", 50, 50, 50, 50]),
                json!(["2026-11-04 07:00", 100, 100, 100, 100]),
                json!(["2026-11-04 08:00", 100, 110, 100, 110]),
                json!(["2026-11-05 07:00", 200, 200, 200, 200]),
            ],
            fetched_at: None,
        });
        let s = build(&i, "custom", now()).unwrap();
        let f = s
            .facts
            .iter()
            .find(|f| f.text.contains("选定阶段"))
            .unwrap();
        assert!((f.value.unwrap() - 10.).abs() < 1e-9);
        assert!(f.scope.contains("2 个可用样本"));
        i.range_end = Some("2026-11-03T00:00:00+08:00".into());
        assert!(build(&i, "custom", now()).is_err());
    }
}
