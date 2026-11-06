use crate::model::{Document, Warehouse};
use anyhow::{ensure, Context, Result};
use serde_json::Value;
use std::{
    fs,
    io::Write,
    path::{Path, PathBuf},
    sync::Mutex,
};
use tauri::{AppHandle, State};
use tauri_plugin_dialog::DialogExt;

#[derive(Default)]
pub struct DesktopStore(Mutex<()>);

pub(crate) fn analysis_warehouses(
    app: &AppHandle,
    store: &DesktopStore,
) -> Result<Vec<Warehouse>, String> {
    let _lock = store.0.lock().map_err(|_| "数据锁不可用")?;
    read(&directory(app).map_err(|e| e.to_string())?, None)
        .map(|document| document.warehouses)
        .map_err(|_| "无法读取交易记录，请检查本地仓库数据".to_string())
}

fn atomic_write(path: &Path, bytes: &[u8]) -> Result<()> {
    let parent = path.parent().context("数据目录无效")?;
    fs::create_dir_all(parent)?;
    let mut file = tempfile::NamedTempFile::new_in(parent)?;
    file.write_all(bytes)?;
    file.as_file().sync_all()?;
    file.persist(path).map_err(|e| e.error)?;
    Ok(())
}

fn read(directory: &Path, legacy: Option<Value>) -> Result<Document> {
    let current = directory.join("tauri-state.json");
    if current.exists() {
        return Document::import(serde_json::from_slice(&fs::read(current)?)?)
            .context("本地数据无效，原文件已保留，请从备份恢复");
    }
    let native = directory.join("gpui-state.json");
    let document = if native.exists() {
        Document::import(serde_json::from_slice(&fs::read(native)?)?)
            .context("GPUI 数据无效，迁移已停止，原文件已保留")?
    } else if directory.join("gpui-migration.json").exists() {
        Document::import(serde_json::from_slice(&fs::read(
            directory.join("gpui-migration.json"),
        )?)?)
        .context("旧版数据无效，迁移已停止，原文件已保留")?
    } else {
        Document::import(legacy.context("请先初始化桌面数据")?)?
    };
    save(directory, &document)?;
    Ok(document)
}

fn save(directory: &Path, document: &Document) -> Result<()> {
    let mut document = document.clone();
    document.validate()?;
    let current = directory.join("tauri-state.json");
    if current.exists() {
        let previous = fs::read(&current)?;
        Document::import(serde_json::from_slice(&previous)?)?;
        atomic_write(&directory.join("tauri-state.previous.json"), &previous)?;
    }
    atomic_write(&current, &serde_json::to_vec_pretty(&document)?)
}

fn directory(app: &AppHandle) -> Result<PathBuf> {
    Ok(super::app_data_dir(app).map_err(anyhow::Error::msg)?)
}

#[tauri::command]
pub async fn load_desktop_state(
    app: AppHandle,
    store: State<'_, DesktopStore>,
    legacy: Value,
) -> Result<Document, String> {
    let _lock = store.0.lock().map_err(|_| "数据锁不可用")?;
    (|| read(&directory(&app)?, Some(legacy)))().map_err(|e| format!("{e:#}"))
}

#[tauri::command]
pub async fn save_desktop_settings(
    app: AppHandle,
    store: State<'_, DesktopStore>,
    snapshot: Value,
) -> Result<(), String> {
    let _lock = store.0.lock().map_err(|_| "数据锁不可用")?;
    (|| {
        let directory = directory(&app)?;
        let mut document = read(&directory, None)?;
        let mut settings = Document::import(snapshot)?.settings;
        settings.bubble_position = document.settings.bubble_position;
        settings.bubble_physical_position = document.settings.bubble_physical_position;
        document.settings = settings;
        save(&directory, &document)
    })()
    .map_err(|e: anyhow::Error| format!("{e:#}"))
}

#[tauri::command]
pub async fn replace_desktop_state(
    app: AppHandle,
    store: State<'_, DesktopStore>,
    snapshot: Value,
) -> Result<Document, String> {
    let _lock = store.0.lock().map_err(|_| "数据锁不可用")?;
    let result = (|| {
        let directory = directory(&app)?;
        let mut document = Document::import(snapshot)?;
        if let Ok(current) = read(&directory, None) {
            document.settings.eula_accepted = current.settings.eula_accepted;
            document.settings.eula_license_version = current.settings.eula_license_version;
            document.settings.auto_start = current.settings.auto_start;
            document.settings.ticket_contact_email = current.settings.ticket_contact_email;
            document.settings.ticket_seen_replies = current.settings.ticket_seen_replies;
        }
        replace_saved_document(&directory, &document)?;
        Ok(document)
    })()
    .map_err(|e: anyhow::Error| format!("{e:#}"));
    let _ = super::append_client_log_entry(
        &app,
        if result.is_ok() { "info" } else { "warn" },
        "desktop_state",
        if result.is_ok() {
            "backup_restored"
        } else {
            "backup_restore_failed"
        },
        "backup restore completed",
        None,
    );
    result
}

fn replace_saved_document(directory: &Path, document: &Document) -> Result<()> {
    let mut document = document.clone();
    document.validate()?;
    let current = directory.join("tauri-state.json");
    if current.exists() && read(directory, None).is_err() {
        let preserved =
            directory.join(format!("tauri-state.corrupt.{}.json", uuid::Uuid::new_v4()));
        atomic_write(&preserved, &fs::read(&current)?)?;
        atomic_write(&current, &serde_json::to_vec_pretty(&document)?)
    } else {
        save(directory, &document)
    }
}

fn backup_value(document: &Document) -> Result<Value> {
    let mut value = serde_json::to_value(document)?;
    for key in [
        "eulaAccepted",
        "eulaLicenseVersion",
        "autoStart",
        "ticketContactEmail",
        "ticketSeenReplyAtMap",
    ] {
        value["settings"]
            .as_object_mut()
            .context("设置无效")?
            .remove(key);
    }
    value["backup"] = serde_json::json!({"format":"goldprice-backup-v3", "version":env!("CARGO_PKG_VERSION"), "createdAt":chrono::Utc::now().to_rfc3339()});
    Ok(value)
}

#[tauri::command]
pub async fn export_desktop_backup(
    app: AppHandle,
    store: State<'_, DesktopStore>,
) -> Result<bool, String> {
    let document = {
        let _lock = store.0.lock().map_err(|_| "数据锁不可用")?;
        read(&directory(&app).map_err(|e| e.to_string())?, None).map_err(|e| e.to_string())?
    };
    let filename = format!(
        "GoldPrice-backup-{}.json",
        chrono::Local::now().format("%Y%m%d-%H%M%S")
    );
    let Some(selected) = app
        .dialog()
        .file()
        .add_filter("JSON 备份", &["json"])
        .set_file_name(&filename)
        .blocking_save_file()
    else {
        return Ok(false);
    };
    let path = selected.into_path().map_err(|_| "请选择本地文件")?;
    let outcome = (|| {
        let bytes = serde_json::to_vec_pretty(&backup_value(&document)?)?;
        atomic_write(&path, &bytes)
    })()
    .map_err(|e: anyhow::Error| format!("备份写入失败：{e:#}"));
    let _ = super::append_client_log_entry(
        &app,
        if outcome.is_ok() { "info" } else { "warn" },
        "desktop_state",
        if outcome.is_ok() {
            "backup_exported"
        } else {
            "backup_export_failed"
        },
        "backup file write completed",
        Some(serde_json::json!({"warehouseCount":document.warehouses.len()})),
    );
    outcome.map(|_| true)
}

#[tauri::command]
pub async fn choose_desktop_backup(app: AppHandle) -> Result<Option<Document>, String> {
    let Some(selected) = app
        .dialog()
        .file()
        .add_filter("JSON 备份", &["json"])
        .blocking_pick_file()
    else {
        return Ok(None);
    };
    let path = selected.into_path().map_err(|_| "请选择本地文件")?;
    let size = fs::metadata(&path).map_err(|_| "无法读取所选文件")?.len();
    if size == 0 || size > 16 * 1024 * 1024 {
        return Err("备份文件为空或超过 16 MB".into());
    }
    let bytes = fs::read(path).map_err(|_| "无法读取所选文件")?;
    let value = serde_json::from_slice(&bytes).map_err(|_| "文件不是有效的 JSON 备份")?;
    Document::import(value)
        .map(Some)
        .map_err(|e| format!("备份校验失败：{e:#}"))
}

#[derive(serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Mutation {
    action: String,
    id: String,
    name: Option<String>,
    ref_price: Option<String>,
    grams: Option<f64>,
    price: Option<f64>,
    cost: Option<f64>,
}

fn mutate(document: &mut Document, mutation: Mutation) -> Result<()> {
    if matches!(mutation.action.as_str(), "create" | "rename" | "update") {
        let name = mutation.name.as_deref().context("请输入名称")?.trim();
        ensure!(
            !name.is_empty() && name.chars().count() <= 80,
            "名称需为 1–80 个字符"
        );
        ensure!(
            !document
                .warehouses
                .iter()
                .any(|w| w.id != mutation.id && w.name == name),
            "仓库名称已存在"
        );
    }
    if mutation.action == "create" {
        let mut warehouse = Warehouse::new(
            mutation.name.context("请输入名称")?,
            mutation.ref_price.context("请选择参考价格")?,
            mutation.grams.unwrap_or(0.),
            mutation.cost.unwrap_or(0.),
        )?;
        warehouse.id = mutation.id;
        document.warehouses.push(warehouse);
    } else {
        let index = document
            .warehouses
            .iter()
            .position(|w| w.id == mutation.id)
            .context("仓库不存在，请刷新重试")?;
        let warehouse = &mut document.warehouses[index];
        match mutation.action.as_str() {
            "buy" | "sell" => warehouse.trade(
                mutation.action == "sell",
                mutation.grams.context("数量无效")?,
                mutation.price.context("价格无效")?,
            )?,
            "adjust" => warehouse.adjust(
                mutation.grams.context("数量无效")?,
                mutation.price.context("成本价无效")?,
            )?,
            "cost" => {
                let cost = mutation.cost.context("成本无效")?;
                ensure!(cost.is_finite(), "净投入成本必须是有效数值");
                warehouse.history.push(serde_json::json!({"type":"adjust","oldCost":warehouse.total_cost,
                    "newCost":cost,"oldGrams":warehouse.total_grams,"newGrams":warehouse.total_grams,"costAfter":cost,"timestamp":chrono::Utc::now().timestamp_millis()}));
                warehouse.total_cost = cost;
            }
            "update" => {
                let name = mutation.name.context("请输入名称")?;
                let reference = mutation.ref_price.context("请选择参考价格")?;
                ensure!(!reference.trim().is_empty(), "请选择参考价格");
                warehouse.name = name.trim().into();
                warehouse.ref_price = reference;
            }
            "rename" => {
                let name = mutation.name.context("请输入名称")?;
                ensure!(!name.trim().is_empty(), "名称不能为空");
                warehouse.name = name.trim().into();
            }
            "reference" => {
                let reference = mutation.ref_price.context("请选择参考价格")?;
                ensure!(!reference.is_empty(), "请选择参考价格");
                warehouse.ref_price = reference;
            }
            "delete" => {
                document.warehouses.remove(index);
            }
            _ => anyhow::bail!("不支持的仓库操作"),
        }
    }
    document.validate()
}

#[tauri::command]
pub async fn mutate_desktop_warehouse(
    app: AppHandle,
    store: State<'_, DesktopStore>,
    mutation: Mutation,
) -> Result<Vec<Warehouse>, String> {
    let _lock = store.0.lock().map_err(|_| "数据锁不可用")?;
    let operation_id = uuid::Uuid::new_v4().to_string();
    let action = mutation.action.clone();
    let warehouse_id = mutation.id.clone();
    let outcome = (|| {
        let directory = directory(&app)?;
        let mut document = read(&directory, None)?;
        mutate(&mut document, mutation)?;
        if matches!(
            action.as_str(),
            "buy" | "sell" | "adjust" | "cost" | "create"
        ) {
            if let Some(entry) = document
                .warehouses
                .iter_mut()
                .find(|w| w.id == warehouse_id)
                .and_then(|w| w.history.last_mut())
            {
                entry["operationId"] = serde_json::json!(operation_id);
            }
        }
        save(&directory, &document)?;
        Ok(document.warehouses)
    })()
    .map_err(|e: anyhow::Error| format!("{e:#}"));
    // Only report success after atomic persistence. Financial amounts remain in the local history.
    let _ = super::append_client_log_entry(
        &app,
        if outcome.is_ok() { "info" } else { "warn" },
        "warehouse",
        if outcome.is_ok() {
            "mutation_committed"
        } else {
            "mutation_rejected"
        },
        "warehouse mutation completed",
        Some(
            serde_json::json!({"action":action,"warehouseId":warehouse_id,"operationId":operation_id,"success":outcome.is_ok()}),
        ),
    );
    outcome
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn imports_gpui_once_preserving_original_and_never_replaces_corrupt_state() {
        let temp = tempfile::tempdir().unwrap();
        let original = serde_json::to_vec(&json!({"schema_version":1,"settings":{"selectedCodes":["gold"],"bubbleRows":2},
            "warehouses":[{"id":"w","name":"测试","refPrice":"gold","totalGrams":2,"totalCost":-10,"costModelVersion":4,"history":[]}]})).unwrap();
        fs::write(temp.path().join("gpui-state.json"), &original).unwrap();
        let mut document = read(temp.path(), None).unwrap();
        assert_eq!(document.warehouses[0].total_cost, -10.);
        document.warehouses[0].name = "迁回后".into();
        save(temp.path(), &document).unwrap();
        assert_eq!(
            read(temp.path(), None).unwrap().warehouses[0].name,
            "迁回后"
        );
        assert_eq!(
            fs::read(temp.path().join("gpui-state.json")).unwrap(),
            original
        );
        assert!(temp.path().join("tauri-state.previous.json").exists());
        fs::write(temp.path().join("tauri-state.json"), b"broken").unwrap();
        assert!(read(temp.path(), Some(json!({"warehouses":[]}))).is_err());
    }

    #[test]
    fn imports_legacy_file_when_webview_origin_has_no_cache() {
        let temp = tempfile::tempdir().unwrap();
        let source = serde_json::to_vec(
            &json!({"storage":{"warehouses":"[]","selectedCodes":"[\"gold\"]","eulaAccepted":"1"}}),
        )
        .unwrap();
        fs::write(temp.path().join("gpui-migration.json"), &source).unwrap();
        let document = read(temp.path(), Some(json!({"warehouses":[]}))).unwrap();
        assert_eq!(document.settings.selected_codes, vec!["gold"]);
        assert!(document.settings.eula_accepted);
        assert_eq!(
            fs::read(temp.path().join("gpui-migration.json")).unwrap(),
            source
        );
    }

    #[test]
    fn trades_use_current_holdings_and_net_investment_model() {
        let mut document = Document::import(json!({"warehouses":[{"id":"w","name":"测试","refPrice":"gold","totalGrams":2,"totalCost":100,"costModelVersion":4}]})).unwrap();
        let sell = |grams| {
            serde_json::from_value(json!({"action":"sell","id":"w","grams":grams,"price":80}))
                .unwrap()
        };
        mutate(&mut document, sell(1.)).unwrap();
        assert_eq!(document.warehouses[0].total_cost, 20.);
        assert!(mutate(&mut document, sell(2.)).is_err());
        mutate(&mut document, sell(1.)).unwrap();
        assert_eq!(document.warehouses[0].total_cost, 0.);
        assert_eq!(document.warehouses[0].history.len(), 2);
    }
    fn mutation(value: Value) -> Mutation {
        serde_json::from_value(value).unwrap()
    }
    #[test]
    fn editing_details_preserves_position_and_history() {
        let mut doc = Document::default();
        mutate(&mut doc, mutation(json!({"action":"create","id":"w","name":"原名称","refPrice":"gold","grams":2.,"cost":1600.}))).unwrap();
        let original = serde_json::to_value(&doc.warehouses[0]).unwrap();
        mutate(
            &mut doc,
            mutation(json!({"action":"update","id":"w","name":"新名称","refPrice":"other"})),
        )
        .unwrap();
        let updated = serde_json::to_value(&doc.warehouses[0]).unwrap();
        assert_eq!(updated["name"], "新名称");
        assert_eq!(updated["refPrice"], "other");
        for field in ["totalGrams", "totalCost", "history"] {
            assert_eq!(original[field], updated[field]);
        }
    }
    #[test]
    fn persisted_fractional_trades_and_negative_cost_round_trip() {
        let temp = tempfile::tempdir().unwrap();
        let mut doc = Document::default();
        mutate(&mut doc, mutation(json!({"action":"create","id":"w","name":"黄金","refPrice":"gold","grams":2.,"cost":100.}))).unwrap();
        save(temp.path(), &doc).unwrap();
        for op in [
            json!({"action":"buy","id":"w","grams":0.1,"price":800.}),
            json!({"action":"sell","id":"w","grams":0.4,"price":1000.}),
        ] {
            let mut fresh = read(temp.path(), None).unwrap();
            mutate(&mut fresh, mutation(op)).unwrap();
            save(temp.path(), &fresh).unwrap();
        }
        let mut restored = read(temp.path(), None).unwrap();
        assert!((restored.warehouses[0].total_grams - 1.7).abs() < 1e-9);
        assert_eq!(restored.warehouses[0].total_cost, -220.);
        assert_eq!(restored.warehouses[0].history[2]["costAfter"], json!(-220.));
        let before = fs::read(temp.path().join("tauri-state.json")).unwrap();
        assert!(mutate(
            &mut restored,
            mutation(json!({"action":"sell","id":"w","grams":5.,"price":1000.}))
        )
        .is_err());
        assert_eq!(
            before,
            fs::read(temp.path().join("tauri-state.json")).unwrap()
        );
        mutate(
            &mut restored,
            mutation(json!({"action":"adjust","id":"w","grams":1.7,"price":-10.})),
        )
        .unwrap();
        save(temp.path(), &restored).unwrap();
        assert_eq!(
            read(temp.path(), None).unwrap().warehouses[0].total_cost,
            -17.
        );
    }
    #[test]
    fn backup_preserves_all_history_and_display_settings_without_machine_identity() {
        let mut doc = Document::default();
        doc.settings.eula_accepted = true;
        doc.settings.eula_license_version = "2".into();
        doc.settings.auto_start = true;
        doc.settings.app_theme = "dark".into();
        doc.settings.selected_codes = vec!["gold".into()];
        doc.settings.selection_saved = true;
        let mut warehouse = Warehouse::new("<测试>".into(), "gold".into(), 1., 100.).unwrap();
        for _ in 0..350 {
            warehouse.trade(false, 0.1, 800.).unwrap();
        }
        doc.warehouses.push(warehouse);
        let value = backup_value(&doc).unwrap();
        assert!(value["settings"].get("autoStart").is_none());
        assert!(value["settings"].get("eulaAccepted").is_none());
        assert!(value.get("install_id").is_none());
        let restored = Document::import(value).unwrap();
        assert_eq!(restored.settings.app_theme, "dark");
        assert_eq!(restored.settings.selected_codes, vec!["gold"]);
        assert_eq!(restored.warehouses[0].history.len(), 351);
        assert_eq!(
            serde_json::to_value(&restored.warehouses).unwrap(),
            serde_json::to_value(&doc.warehouses).unwrap()
        );
    }
    #[test]
    fn invalid_backups_and_duplicate_names_are_rejected() {
        assert!(Document::import(json!({"config":{}})).is_err());
        assert!(Document::import(json!({"warehouses":[{"id":"w","name":"test","refPrice":"gold","totalGrams":-1.,"totalCost":0.,"costModelVersion":4}]})).is_err());
        let mut doc = Document::default();
        mutate(
            &mut doc,
            mutation(json!({"action":"create","id":"a","name":"同名","refPrice":"gold"})),
        )
        .unwrap();
        assert!(mutate(
            &mut doc,
            mutation(json!({"action":"create","id":"b","name":"同名","refPrice":"gold"}))
        )
        .is_err());
    }
    #[test]
    fn explicit_restore_preserves_corrupt_file_and_replaces_only_with_valid_data() {
        let temp = tempfile::tempdir().unwrap();
        let current = temp.path().join("tauri-state.json");
        fs::write(&current, b"corrupt original").unwrap();
        let doc = Document::default();
        replace_saved_document(temp.path(), &doc).unwrap();
        assert!(read(temp.path(), None).is_ok());
        let corrupt = fs::read_dir(temp.path())
            .unwrap()
            .flatten()
            .find(|entry| entry.file_name().to_string_lossy().contains(".corrupt."))
            .unwrap();
        assert_eq!(fs::read(corrupt.path()).unwrap(), b"corrupt original");
    }
}
