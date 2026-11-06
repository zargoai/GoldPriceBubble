use anyhow::{Context, Result};
use std::path::Path;

fn validate_registration(enabled: bool, development: bool) -> Result<()> {
    anyhow::ensure!(
        !enabled || !development,
        "开发模式依赖本地页面服务，不能设为开机启动。请使用独立构建或安装版。"
    );
    Ok(())
}

pub fn refresh_registration() -> Result<()> {
    if !tauri::is_dev() && enabled()? {
        set(true)?;
    }
    Ok(())
}
#[cfg(windows)]
mod registry {
    use super::*;
    use std::io::ErrorKind;
    use winreg::{enums::*, RegKey};

    const RUN: &str = "Software\\Microsoft\\Windows\\CurrentVersion\\Run";
    const APPROVED: &str =
        "Software\\Microsoft\\Windows\\CurrentVersion\\Explorer\\StartupApproved\\Run";

    fn command(path: &Path) -> Result<String> {
        let path = path.to_str().context("程序路径无效")?;
        anyhow::ensure!(!path.contains(['"', '\r', '\n']), "程序路径无效");
        Ok(format!("\"{path}\" --background"))
    }

    fn remove(key: &RegKey, name: &str) -> Result<()> {
        match key.delete_value(name) {
            Ok(()) => Ok(()),
            Err(error) if error.kind() == ErrorKind::NotFound => Ok(()),
            Err(error) => Err(error.into()),
        }
    }

    pub fn set(enabled: bool) -> Result<()> {
        validate_registration(enabled, tauri::is_dev())?;
        let root = RegKey::predef(HKEY_CURRENT_USER);
        let (run, _) = root.create_subkey(RUN)?;
        if enabled {
            run.set_value("GoldPrice", &command(&std::env::current_exe()?)?)?;
            let (approved, _) = root.create_subkey(APPROVED)?;
            let mut bytes = vec![0; 12];
            bytes[0] = 2;
            approved.set_raw_value(
                "GoldPrice",
                &winreg::RegValue {
                    vtype: REG_BINARY,
                    bytes,
                },
            )?;
        } else {
            remove(&run, "GoldPrice")?;
        }
        Ok(())
    }

    pub fn enabled() -> Result<bool> {
        let root = RegKey::predef(HKEY_CURRENT_USER);
        let run = match root.open_subkey(RUN) {
            Ok(key) => key,
            Err(error) if error.kind() == ErrorKind::NotFound => return Ok(false),
            Err(error) => return Err(error.into()),
        };
        match run.get_value::<String, _>("GoldPrice") {
            Ok(value) if !value.trim().is_empty() => {}
            Ok(_) => return Ok(false),
            Err(error) if error.kind() == ErrorKind::NotFound => return Ok(false),
            Err(error) => return Err(error.into()),
        }
        if let Ok(approved) = root.open_subkey(APPROVED) {
            if let Ok(value) = approved.get_raw_value("GoldPrice") {
                if value.bytes.len() >= 4 {
                    let state = u32::from_le_bytes(value.bytes[..4].try_into().unwrap());
                    return Ok(!matches!(state, 3 | 7));
                }
            }
        }
        Ok(true)
    }

    #[cfg(test)]
    mod tests {
        use super::*;
        #[test]
        fn quotes_executable_without_a_shell_and_disables_idempotently() {
            assert_eq!(
                command(Path::new(r"C:\Program Files\GoldPrice\goldprice.exe")).unwrap(),
                r#""C:\Program Files\GoldPrice\goldprice.exe" --background"#
            );
            let root = RegKey::predef(HKEY_CURRENT_USER);
            let path = format!(
                "Software\\GoldPrice\\AutostartTests\\{}",
                uuid::Uuid::new_v4()
            );
            let (key, _) = root.create_subkey(&path).unwrap();
            key.set_value("GoldPrice", &"test").unwrap();
            remove(&key, "GoldPrice").unwrap();
            remove(&key, "GoldPrice").unwrap();
            drop(key);
            root.delete_subkey_all(path).unwrap();
        }
    }
}

#[cfg(windows)]
pub use registry::{enabled, set};

#[cfg(not(windows))]
fn launcher() -> Result<auto_launch::AutoLaunch> {
    let path = std::env::current_exe()?;
    let mut builder = auto_launch::AutoLaunchBuilder::new();
    builder
        .set_app_name("GoldPrice")
        .set_app_path(path.to_str().context("程序路径无效")?)
        .set_args(&["--background"]);
    #[cfg(target_os = "macos")]
    builder.set_use_launch_agent(true);
    Ok(builder.build()?)
}
#[cfg(not(windows))]
pub fn set(enabled: bool) -> Result<()> {
    validate_registration(enabled, tauri::is_dev())?;
    let launcher = launcher()?;
    if enabled {
        launcher.enable()?;
    } else if launcher.is_enabled()? {
        launcher.disable()?;
    }
    Ok(())
}
#[cfg(not(windows))]
pub fn enabled() -> Result<bool> {
    Ok(launcher()?.is_enabled()?)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_self_contained_builds_can_enable_startup() {
        assert!(validate_registration(true, true).is_err());
        assert!(validate_registration(false, true).is_ok());
        assert!(validate_registration(true, false).is_ok());
        assert!(validate_registration(false, false).is_ok());
    }
}
