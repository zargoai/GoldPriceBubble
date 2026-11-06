use anyhow::{bail, ensure, Result};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::BTreeMap;

pub const VERSION: &str = env!("CARGO_PKG_VERSION");

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Settings {
    pub selected_codes: Vec<String>,
    pub selection_saved: bool,
    pub bubble_rows: usize,
    pub bubble_minimal: bool,
    pub bubble_theme: String,
    pub bubble_theme_color: String,
    pub bubble_font_size: u32,
    pub bubble_font_color: String,
    pub bubble_opacity: u32,
    pub show_pnl: bool,
    pub selected_pnl_warehouses: Vec<String>,
    pub price_display_mode: String,
    pub taskbar_hide_labels: bool,
    pub taskbar_placement: String,
    pub auto_start: bool,
    pub eula_accepted: bool,
    pub eula_license_version: String,
    pub app_theme: String,
    pub bubble_position: Option<[f32; 2]>,
    pub bubble_physical_position: Option<[i32; 2]>,
    pub ticket_contact_email: String,
    #[serde(rename = "ticketSeenReplyAtMap")]
    pub ticket_seen_replies: BTreeMap<String, String>,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            selected_codes: vec![],
            selection_saved: false,
            bubble_rows: 2,
            bubble_minimal: false,
            bubble_theme: "light".into(),
            bubble_theme_color: "blue".into(),
            bubble_font_size: 12,
            bubble_font_color: "black".into(),
            bubble_opacity: 100,
            show_pnl: false,
            selected_pnl_warehouses: vec![],
            price_display_mode: "bubble".into(),
            taskbar_hide_labels: false,
            taskbar_placement: "right".into(),
            auto_start: false,
            eula_accepted: false,
            eula_license_version: String::new(),
            app_theme: "light".into(),
            bubble_position: None,
            bubble_physical_position: None,
            ticket_contact_email: String::new(),
            ticket_seen_replies: BTreeMap::new(),
        }
    }
}

impl Settings {
    pub fn normalize(&mut self) {
        self.bubble_rows = self.bubble_rows.clamp(1, 20);
        self.bubble_font_size = self.bubble_font_size.clamp(10, 28);
        self.bubble_opacity = self.bubble_opacity.clamp(20, 100);
        let mut codes = vec![];
        for code in &self.selected_codes {
            if !codes.contains(code) && !code.is_empty() {
                codes.push(code.clone());
            }
        }
        codes.truncate(self.bubble_rows);
        self.selected_codes = codes;
        if self.price_display_mode != "taskbar" {
            self.price_display_mode = "bubble".into();
        }
        if self.taskbar_placement != "left" {
            self.taskbar_placement = "right".into();
        }
        if self
            .bubble_position
            .is_some_and(|p| !p.iter().all(|n| n.is_finite()))
        {
            self.bubble_position = None;
        }
    }
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Warehouse {
    pub id: String,
    pub name: String,
    pub ref_price: String,
    #[serde(default)]
    pub total_grams: f64,
    #[serde(default)]
    pub total_cost: f64,
    #[serde(default)]
    pub cost_model_version: u32,
    #[serde(default)]
    pub history: Vec<Value>,
    #[serde(flatten)]
    pub extra: BTreeMap<String, Value>,
}

pub fn round_money(n: f64) -> f64 {
    // Match Math.round((value + Number.EPSILON) * 100), including negative costs.
    ((n + f64::EPSILON) * 100.0 + 0.5).floor() / 100.0
}

pub fn format_price(value: f64) -> String {
    let text = format!("{value:.5}");
    text.trim_end_matches('0').trim_end_matches('.').to_string()
}

impl Warehouse {
    pub fn new(name: String, ref_price: String, grams: f64, cost: f64) -> Result<Self> {
        ensure!(!name.trim().is_empty(), "请输入仓库名称");
        ensure!(!ref_price.is_empty(), "请选择参考价格");
        ensure!(
            grams.is_finite() && grams >= 0.0 && cost.is_finite() && cost >= 0.0,
            "数量和成本必须是有效的非负数"
        );
        let mut w = Self {
            id: uuid::Uuid::new_v4().to_string(),
            name: name.trim().into(),
            ref_price,
            total_grams: grams,
            total_cost: round_money(cost),
            cost_model_version: 4,
            history: vec![],
            extra: BTreeMap::new(),
        };
        ensure!(grams > 0.0 || cost == 0.0, "空仓不能设置初始成本");
        if grams > 0.0 {
            w.history
                .push(json!({"type":"open","grams":grams,"price":cost/grams,
                "amount":round_money(cost),"gramsAfter":grams,"costAfter":round_money(cost),"timestamp":chrono::Utc::now().timestamp_millis()}));
        }
        Ok(w)
    }

    pub fn normalize(&mut self) -> Result<()> {
        ensure!(
            self.cost_model_version <= 4,
            "仓库成本模型由更新版本创建，请先升级客户端"
        );
        ensure!(
            self.total_grams.is_finite() && self.total_cost.is_finite(),
            "仓库数值无效"
        );
        ensure!(
            !self.id.trim().is_empty()
                && !self.name.trim().is_empty()
                && !self.ref_price.trim().is_empty(),
            "仓库标识、名称和参考金价不能为空"
        );
        ensure!(self.total_grams >= -1e-9, "持仓数量不能为负数");
        ensure!(
            self.history.iter().all(Value::is_object),
            "交易记录格式无效"
        );
        self.total_grams = self.total_grams.max(0.0);
        if self.cost_model_version < 3 {
            let realized = if self.cost_model_version >= 2 {
                number(self.extra.get("realizedPnl"))
            } else {
                self.derive_realized()
            };
            if self.history.is_empty() || self.extra.contains_key("historyTrimmedAt") {
                self.total_cost -= realized;
            } else {
                let (mut grams, mut invested) = (0.0_f64, 0.0_f64);
                for entry in &self.history {
                    let q = number(entry.get("grams")).max(0.0);
                    let p = number(entry.get("price")).max(0.0);
                    match entry["type"].as_str().unwrap_or("") {
                        "buy" | "open" => {
                            grams += q;
                            invested += q * p;
                        }
                        "sell" if grams > 0.0 => {
                            let sold = q.min(grams);
                            invested -= entry
                                .get("proceeds")
                                .and_then(Value::as_f64)
                                .unwrap_or(sold * p);
                            grams -= sold;
                        }
                        "adjust" => {
                            grams = number(entry.get("newGrams").or(entry.get("newCost"))).max(0.0);
                            invested = entry
                                .get("costAfter")
                                .or(entry.get("newCost"))
                                .and_then(Value::as_f64)
                                .unwrap_or(grams * number(entry.get("newCostPrice")).max(0.0));
                        }
                        _ => {}
                    }
                }
                self.total_cost = invested;
            }
        }
        self.total_cost = round_money(self.total_cost);
        self.cost_model_version = 4;
        self.extra.remove("realizedPnl");
        self.extra.remove("inventoryCost");
        Ok(())
    }

    fn derive_realized(&self) -> f64 {
        if self.extra.contains_key("historyTrimmedAt") {
            return 0.0;
        }
        let (mut grams, mut cost, mut realized) = (0.0_f64, 0.0_f64, 0.0_f64);
        for entry in &self.history {
            let q = number(entry.get("grams"));
            let p = number(entry.get("price"));
            match entry["type"].as_str().unwrap_or("") {
                "adjust" => return 0.0,
                "buy" | "open" if q > 0.0 && p > 0.0 => {
                    grams += q;
                    cost += q * p;
                }
                "sell" if q > 0.0 && grams > 0.0 => {
                    let sold = q.min(grams);
                    let basis = cost * sold / grams;
                    realized += sold * p - basis;
                    cost -= basis;
                    grams -= sold;
                }
                _ => {}
            }
        }
        realized
    }

    pub fn trade(&mut self, sell: bool, grams: f64, price: f64) -> Result<()> {
        ensure!(
            grams.is_finite() && grams > 0.0 && price.is_finite() && price > 0.0,
            "请输入有效的交易数量和成交价"
        );
        ensure!(
            !sell || grams <= self.total_grams,
            "卖出数量不能超过当前持仓"
        );
        let amount = round_money(grams * price);
        ensure!(amount.is_finite(), "成交金额超出范围");
        self.total_grams += if sell { -grams } else { grams };
        self.total_cost = round_money(self.total_cost + if sell { -amount } else { amount });
        if sell && self.total_grams.abs() < 1e-9 {
            self.total_grams = 0.0;
            self.total_cost = 0.0;
        }
        let mut entry = json!({"type":if sell {"sell"} else {"buy"},"grams":grams,"price":price,
            "timestamp":chrono::Utc::now().timestamp_millis(),"gramsAfter":self.total_grams,"costAfter":self.total_cost});
        entry[if sell { "proceeds" } else { "amount" }] = json!(amount);
        self.history.push(entry);
        Ok(())
    }

    pub fn adjust(&mut self, grams: f64, cost_price: f64) -> Result<()> {
        ensure!(
            grams.is_finite() && grams >= 0.0 && cost_price.is_finite(),
            "数量必须非负，净投入克价必须是有效数值"
        );
        let cost = round_money(grams * cost_price);
        ensure!(cost.is_finite(), "成本金额超出范围");
        self.history.push(
            json!({"type":"adjust","oldGrams":self.total_grams,"oldCost":self.total_cost,
            "newGrams":grams,"newCost":cost,"newCostPrice":cost_price,
            "gramsAfter":grams,"costAfter":cost,"timestamp":chrono::Utc::now().timestamp_millis()}),
        );
        self.total_grams = grams;
        self.total_cost = cost;
        Ok(())
    }

    pub fn pnl(&self, price: Option<f64>) -> Option<f64> {
        price
            .filter(|p| p.is_finite() && *p > 0.0)
            .map(|p| round_money(round_money(self.total_grams * p) - self.total_cost))
    }
}

fn number(v: Option<&Value>) -> f64 {
    v.and_then(|v| v.as_f64().or_else(|| v.as_str()?.parse().ok()))
        .filter(|v| v.is_finite())
        .unwrap_or(0.0)
}

#[derive(Clone, Default, Debug, Deserialize, Serialize)]
#[serde(default)]
pub struct Document {
    pub schema_version: u32,
    pub settings: Settings,
    pub warehouses: Vec<Warehouse>,
}

impl Document {
    pub fn validate(&mut self) -> Result<()> {
        ensure!(
            self.schema_version <= 1,
            "数据由更新版本创建，请先升级客户端"
        );
        self.schema_version = 1;
        self.settings.normalize();
        let mut ids = std::collections::HashSet::new();
        for w in &mut self.warehouses {
            ensure!(ids.insert(w.id.clone()), "仓库 ID 重复");
            w.normalize()?;
        }
        Ok(())
    }

    pub fn import(value: Value) -> Result<Self> {
        if value.get("schema_version").is_some() {
            ensure!(
                value.get("warehouses").is_some_and(Value::is_array),
                "备份缺少仓库列表"
            );
            let mut doc: Self = serde_json::from_value(value)?;
            doc.validate()?;
            return Ok(doc);
        }
        if let Some(config) = value.get("config").filter(|v| v.is_object()) {
            ensure!(
                value.get("warehouses").is_some_and(Value::is_array),
                "备份缺少仓库列表"
            );
            let mut doc = Self {
                schema_version: 1,
                settings: serde_json::from_value(config.clone())?,
                warehouses: serde_json::from_value(
                    value.get("warehouses").cloned().unwrap_or(json!([])),
                )?,
            };
            doc.settings.selection_saved = config.get("selectedCodes").is_some();
            doc.validate()?;
            return Ok(doc);
        }
        let source = value.get("storage").unwrap_or(&value);
        ensure!(source.is_object(), "备份格式无效");
        ensure!(
            source.get("warehouses").is_some() || source.get("selectedCodes").is_some(),
            "不是 GoldPrice 数据备份"
        );
        let mut settings = serde_json::Map::new();
        for (key, v) in source.as_object().unwrap() {
            let parsed = if let Some(s) = v.as_str() {
                serde_json::from_str::<Value>(s).unwrap_or_else(|_| v.clone())
            } else {
                v.clone()
            };
            let key = match key.as_str() {
                "pnl_selected_warehouses" => "selectedPnlWarehouses",
                "eulaLicenseVersion" => {
                    settings.insert(
                        "eulaLicenseVersion".into(),
                        json!(v.as_str().unwrap_or_default()),
                    );
                    continue;
                }
                "eulaAccepted" => {
                    settings.insert(
                        "eulaAccepted".into(),
                        json!(parsed == json!(1) || parsed == json!(true)),
                    );
                    continue;
                }
                _ => key,
            };
            settings.insert(key.to_string(), parsed);
        }
        settings.insert(
            "selectionSaved".into(),
            json!(source.get("selectedCodes").is_some()),
        );
        let warehouses = settings.remove("warehouses").unwrap_or(json!([]));
        let mut doc = Self {
            schema_version: 1,
            settings: serde_json::from_value(Value::Object(settings))?,
            warehouses: serde_json::from_value(warehouses)?,
        };
        doc.validate()?;
        Ok(doc)
    }
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct Field {
    pub code: String,
    pub name: String,
    pub currency: String,
}

#[derive(Clone, Debug)]
pub struct Quote {
    pub field: Field,
    pub value: Option<f64>,
}

pub fn display_unit(unit: &str) -> &str {
    match unit.trim() {
        "元" | "人民币" | "CNY" | "RMB" | "￥" => "¥",
        "美元" | "美金" | "USD" => "$",
        "元/克" | "元/g" => "¥/g",
        "美元/盎司" => "$/oz",
        "克" => "g",
        "盎司" => "oz",
        "桶" => "bbl",
        other => other,
    }
}

pub fn parse_fields(value: Value) -> Result<BTreeMap<String, Field>> {
    let mut fields = BTreeMap::new();
    for (key, v) in value
        .as_object()
        .ok_or_else(|| anyhow::anyhow!("价格字段格式无效"))?
    {
        let field = if let Some(a) = v.as_array().filter(|a| a.len() >= 3) {
            Field {
                code: a[0].as_str().unwrap_or(key).into(),
                name: a[1].as_str().unwrap_or(key).into(),
                currency: display_unit(a[2].as_str().unwrap_or("¥")).into(),
            }
        } else if v.is_object() {
            Field {
                code: v["code"].as_str().unwrap_or(key).into(),
                name: v["name"].as_str().unwrap_or(key).into(),
                currency: display_unit(v["currency"].as_str().unwrap_or("¥")).into(),
            }
        } else {
            continue;
        };
        fields.insert(key.clone(), field);
    }
    ensure!(
        !fields.is_empty() && fields.len() <= 256,
        "价格字段数量无效"
    );
    Ok(fields)
}

pub fn parse_quotes(schema: &[String], fields: &BTreeMap<String, Field>, data: &str) -> Vec<Quote> {
    let mut quotes: Vec<_> = schema
        .iter()
        .zip(data.split(','))
        .filter_map(|(key, v)| {
            let field = fields.get(key)?.clone();
            let value = v
                .trim()
                .parse::<f64>()
                .ok()
                .filter(|v| v.is_finite() && *v > 0.0);
            Some(Quote { field, value })
        })
        .collect();
    let get = |code: &str| {
        quotes
            .iter()
            .find(|q| q.field.code == code)
            .and_then(|q| q.value)
    };
    if let (Some(ny), Some(lon)) = (get("hf_GC"), get("hf_XAU")) {
        quotes.push(Quote {
            field: Field {
                code: "CALC_NY_LON_DIFF".into(),
                name: "纽伦差".into(),
                currency: "$".into(),
            },
            value: Some(ny - lon),
        });
        quotes.push(Quote {
            field: Field {
                code: "CALC_NY_LON_DIFF_PCT".into(),
                name: "纽伦比".into(),
                currency: "%".into(),
            },
            value: Some((ny - lon) / lon * 100.0),
        });
    }
    quotes
}

#[derive(Clone, Debug, PartialEq, Deserialize, Serialize)]
pub struct Bar {
    pub time: String,
    pub open: f64,
    pub high: f64,
    pub low: f64,
    pub close: f64,
}

pub fn parse_bars(value: Value) -> Result<Vec<Bar>> {
    let rows = value
        .as_array()
        .ok_or_else(|| anyhow::anyhow!("K 线数据格式无效"))?;
    let mut bars = vec![];
    for row in rows {
        let Some(a) = row.as_array().filter(|r| r.len() >= 5) else {
            continue;
        };
        let values: Vec<_> = a[1..5].iter().map(|v| number(Some(v))).collect();
        if values.iter().any(|v| *v <= 0.0) {
            continue;
        }
        bars.push(Bar {
            time: a[0].as_str().unwrap_or("").into(),
            open: values[0],
            high: values[1],
            low: values[2],
            close: values[3],
        });
    }
    if bars.len() > 100_000 {
        bail!("K 线数据过大");
    }
    Ok(bars)
}

pub fn chart_range(
    mut recent: Vec<Bar>,
    daily: Vec<Bar>,
    days: u32,
    now: chrono::NaiveDateTime,
) -> Vec<Bar> {
    use chrono::Timelike;
    let cutoff = (now - chrono::Duration::days(days as i64))
        .format("%Y-%m-%d %H:%M")
        .to_string();
    let mut bars = if days == 30 {
        let recent_days: std::collections::HashSet<_> = recent
            .iter()
            .map(|b| b.time.get(..10).unwrap_or(&b.time).to_string())
            .collect();
        daily
            .into_iter()
            .filter(|b| !recent_days.contains(b.time.get(..10).unwrap_or(&b.time)))
            .chain(recent)
            .filter(|b| b.time >= cutoff)
            .collect::<Vec<_>>()
    } else if days == 0 {
        let date = now.date() - chrono::Duration::days(if now.hour() < 6 { 1 } else { 0 });
        let start = format!("{date} 06:00");
        recent.retain(|b| b.time >= start);
        if recent.len() >= 2 {
            let close = recent[1].close;
            recent[0].open = close;
            recent[0].high = close;
            recent[0].low = close;
            recent[0].close = close;
        }
        recent
    } else if days == 7 && !recent.is_empty() {
        recent
    } else {
        let source = if recent.is_empty() { daily } else { recent };
        source
            .into_iter()
            .filter(|b| {
                let time = if b.time.len() == 10 {
                    format!("{} 23:59", b.time)
                } else {
                    b.time.clone()
                };
                time >= cutoff
            })
            .collect()
    };
    bars.sort_by(|a, b| a.time.cmp(&b.time));
    if days == 0 {
        let mut merged: Vec<Bar> = vec![];
        for mut bar in bars {
            if let Some(minute) = bar.time.get(14..16).and_then(|s| s.parse::<u32>().ok()) {
                bar.time
                    .replace_range(14..16, &format!("{:02}", minute / 10 * 10));
            }
            if let Some(last) = merged.last_mut().filter(|b| b.time == bar.time) {
                last.high = last.high.max(bar.high);
                last.low = last.low.min(bar.low);
                last.close = bar.close;
            } else {
                merged.push(bar);
            }
        }
        bars = merged;
    } else {
        let step = match days {
            365 => 2,
            1095 => 10,
            1825 => 21,
            _ => 1,
        };
        if step > 1 {
            bars = bars
                .chunks(step)
                .map(|chunk| Bar {
                    time: chunk[0].time.clone(),
                    open: chunk[0].open,
                    high: chunk
                        .iter()
                        .map(|b| b.high)
                        .fold(f64::NEG_INFINITY, f64::max),
                    low: chunk.iter().map(|b| b.low).fold(f64::INFINITY, f64::min),
                    close: chunk.last().unwrap().close,
                })
                .collect();
        }
    }
    if bars.len() > 2200 {
        bars.drain(..bars.len() - 2200);
    }
    bars
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn persists_license_revision_without_converting_it_to_a_number() {
        let doc = Document::import(
            json!({"storage":{"warehouses":"[]","eulaAccepted":"1","eulaLicenseVersion":"2"}}),
        )
        .unwrap();
        assert!(doc.settings.eula_accepted);
        assert_eq!(doc.settings.eula_license_version, "2");
    }

    #[test]
    fn normalizes_display_units_without_changing_product_names() {
        let fields = parse_fields(json!({
            "cny": ["cny", "在岸人民币", "元"],
            "usd": {"name":"伦敦金", "currency":"美元"},
            "ratio": ["ratio", "纽伦比", "%"]
        }))
        .unwrap();
        assert_eq!(fields["cny"].currency, "¥");
        assert_eq!(fields["cny"].name, "在岸人民币");
        assert_eq!(fields["usd"].currency, "$");
        assert_eq!(fields["ratio"].currency, "%");
        assert_eq!(display_unit("元/克"), "¥/g");
        assert_eq!(display_unit("美元/盎司"), "$/oz");
    }

    #[test]
    fn imports_exported_legacy_config_without_losing_selection_or_costs() {
        let doc = Document::import(json!({"version":"2.0","config":{
            "selectedCodes":["gold"],"bubbleRows":12,"bubbleFontSize":13,"autoStart":true},
            "warehouses":[{"id":"legacy","name":"test","refPrice":"gold","totalGrams":2,
                "totalCost":-100,"costModelVersion":4,"history":[]}]}))
        .unwrap();
        assert_eq!(doc.settings.selected_codes, vec!["gold"]);
        assert_eq!(doc.settings.bubble_rows, 12);
        assert!(doc.settings.selection_saved && doc.settings.auto_start);
        assert_eq!(doc.warehouses[0].total_cost, -100.);
    }

    #[test]
    fn chart_today_uses_six_am_boundary_and_ten_minute_ohlc() {
        let now =
            chrono::NaiveDateTime::parse_from_str("2026-10-30 05:30", "%Y-%m-%d %H:%M").unwrap();
        let bars = parse_bars(json!([
            ["2026-10-29 05:55", 1, 1, 1, 1],
            ["2026-10-29 06:00", 100, 100, 100, 100],
            ["2026-10-29 06:05", 102, 106, 101, 104],
            ["2026-10-29 06:10", 104, 108, 103, 107]
        ]))
        .unwrap();
        let ranged = chart_range(bars, vec![], 0, now);
        assert_eq!(ranged.len(), 2);
        assert_eq!(
            (
                ranged[0].open,
                ranged[0].high,
                ranged[0].low,
                ranged[0].close
            ),
            (104., 106., 101., 104.)
        );
        assert_eq!(ranged[1].time, "2026-10-29 06:10");
    }

    #[test]
    fn chart_month_merges_daily_and_recent_without_duplicate_days() {
        let now =
            chrono::NaiveDateTime::parse_from_str("2026-10-30 12:00", "%Y-%m-%d %H:%M").unwrap();
        let daily = parse_bars(json!([
            ["2026-10-01", 2, 3, 1, 2],
            ["2026-10-29", 3, 4, 2, 3]
        ]))
        .unwrap();
        let recent = parse_bars(json!([
            ["2026-10-29 09:00", 4, 6, 3, 5],
            ["2026-10-29 10:00", 5, 7, 4, 6]
        ]))
        .unwrap();
        let result = chart_range(recent, daily, 30, now);
        assert_eq!(result.len(), 3);
        assert_eq!(result[1].open, 4.);
    }

    #[test]
    fn selling_reduces_net_investment_and_clear_resets_cost() {
        let mut w = Warehouse::new("黄金".into(), "gold".into(), 10.0, 5000.0).unwrap();
        w.trade(true, 5.0, 1100.0).unwrap();
        assert_eq!((w.total_grams, w.total_cost), (5.0, -500.0));
        assert_eq!(w.pnl(Some(600.0)), Some(3500.0));
        w.trade(true, 5.0, 600.0).unwrap();
        assert_eq!((w.total_grams, w.total_cost), (0.0, 0.0));
        assert!(w.trade(true, 1.0, 600.0).is_err());
        assert_eq!(w.pnl(None), None);
    }

    #[test]
    fn imports_legacy_local_storage_and_preserves_history() {
        let doc = Document::import(json!({"storage":{"selectedCodes":"[\"gold\"]","bubbleRows":"3",
            "eulaAccepted":"1","warehouses":"[{\"id\":\"w\",\"name\":\"test\",\"refPrice\":\"gold\",\"totalGrams\":5,\"totalCost\":2000,\"costModelVersion\":4,\"history\":[],\"historyTrimmedAt\":123}]"}})).unwrap();
        assert!(doc.settings.eula_accepted);
        assert_eq!(doc.settings.bubble_rows, 3);
        assert_eq!(doc.warehouses[0].extra["historyTrimmedAt"], 123);
    }

    #[test]
    fn legacy_cost_replays_net_proceeds() {
        let mut w: Warehouse = serde_json::from_value(json!({"id":"w","name":"w","refPrice":"g",
            "totalGrams":5,"totalCost":2500,"costModelVersion":2,"history":[
                {"type":"open","grams":10,"price":500},{"type":"sell","grams":5,"price":600}]}))
        .unwrap();
        w.normalize().unwrap();
        assert_eq!(w.total_cost, 2000.0);
        assert_eq!(w.cost_model_version, 4);
    }

    #[test]
    fn schema_order_and_unavailable_prices_are_preserved() {
        let fields =
            parse_fields(json!({"a":["hf_GC","纽约金","$"],"b":["hf_XAU","伦敦金","$"]})).unwrap();
        let schema = vec!["b".into(), "a".into()];
        let q = parse_quotes(&schema, &fields, "2000,2010");
        assert_eq!(q[0].field.code, "hf_XAU");
        assert_eq!(q[2].value, Some(10.0));
        assert_eq!(parse_quotes(&schema, &fields, "NaN,0")[0].value, None);
    }
}
