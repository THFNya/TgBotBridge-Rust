use std::os::windows::process::CommandExt;
use std::process::Command;

const CREATE_NO_WINDOW: u32 = 0x0800_0000;
pub const TASK_NAME: &str = "TgBotBridge";

fn schtasks(args: &[&str]) -> Result<std::process::Output, String> {
    Command::new("schtasks.exe")
        .args(args)
        .creation_flags(CREATE_NO_WINDOW)
        .output()
        .map_err(|e| format!("schtasks: {e}"))
}

pub fn task_exists() -> bool {
    schtasks(&["/Query", "/TN", TASK_NAME])
        .map(|o| o.status.success())
        .unwrap_or(false)
}

pub fn enable(exe: &std::path::Path) -> Result<(), String> {
    let exe = exe.to_string_lossy();
    let tr = format!("\"{exe}\" --autostart");
    let out = schtasks(&[
        "/Create",
        "/TN",
        TASK_NAME,
        "/TR",
        &tr,
        "/SC",
        "ONLOGON",
        "/RL",
        "HIGHEST",
        "/DELAY",
        "0000:10",
        "/F",
    ])?;
    if !out.status.success() {
        let detail = String::from_utf8_lossy(&out.stderr).trim().to_string();
        return Err(if crate::i18n::is_en() {
            format!("Failed to create autostart task: {detail}")
        } else {
            format!("Не удалось создать задачу автозапуска: {detail}")
        });
    }
    crate::log_line("Autostart task created");
    Ok(())
}

pub fn disable() -> Result<(), String> {
    if !task_exists() {
        return Ok(());
    }
    let out = schtasks(&["/Delete", "/TN", TASK_NAME, "/F"])?;
    if !out.status.success() {
        let detail = String::from_utf8_lossy(&out.stderr).trim().to_string();
        return Err(if crate::i18n::is_en() {
            format!("Failed to remove autostart task: {detail}")
        } else {
            format!("Не удалось удалить задачу автозапуска: {detail}")
        });
    }
    crate::log_line("Autostart task removed");
    Ok(())
}
