use crate::config::Paths;
use std::fs;

/// Ensure the native tg-ws-proxy binary is available in the writable data directory.
/// The bundled copy lives next to TgBotBridge.exe and is copied on first start.
pub fn ensure_runtime(paths: &Paths) -> Result<(), String> {
    paths.ensure().map_err(|e| format!("create data dirs: {e}"))?;
    fs::create_dir_all(paths.components_dir())
        .map_err(|e| format!("create components dir: {e}"))?;
    let dst = paths.tgws_exe();
    if !dst.exists() {
        let src = paths.bundled_tgws_exe();
        if !src.exists() {
            return Err(crate::i18n::tr(
                "Не найден tg-ws-proxy.exe рядом с приложением. Сборка неполная.",
                "tg-ws-proxy.exe was not found next to the application. The build is incomplete.",
            )
            .into());
        }
        fs::copy(&src, &dst)
            .map_err(|e| format!("copy tg-ws-proxy.exe {} -> {}: {e}", src.display(), dst.display()))?;
    }
    Ok(())
}
