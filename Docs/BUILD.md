# Сборка и проверка

## Требования

- Windows 10/11 x64.
- Rust 1.85+ (edition 2024 в зависимостях grammers; проверено на Rust 1.100.1,
  target `x86_64-pc-windows-gnu`).
- MinGW-w64 (`windres`, `gcc`) для ресурсов и линковки.
- Сеть для загрузки крейтов при первой сборке.
- `Tools\dl\tg-ws-proxy-x86_64-pc-windows-gnu.zip` (уже лежит в проекте).

Скрипт `Tools\scripts\build.ps1` ищет тулчейн в `Tools\toolchain` (как в
оригинальном проекте), иначе использует `cargo` из `PATH`.

## Сборка

```powershell
powershell -NoProfile -ExecutionPolicy Bypass -File Tools\scripts\build.ps1 -Release
```

Результат:

- `App\TgBotBridge.exe`;
- `App\tg-ws-proxy.exe`;
- `App\Docs`, `App\licenses`;
- `Release\TgBotBridge-Rust-2.1.2-Windows.zip` (структура `App/...`).

## Тесты

```powershell
cargo test
```

Покрыты: версии/обновления, выбор релизных ассетов, распаковка app-root без
`data/`, парсинг конфига, i18n.

## Проверка сети без реальных секретов

Можно запустить приложение с тестовым конфигом и фиктивным токеном. Запрос
`getMe` должен вернуть ошибку Telegram (например, `API_ID_INVALID`), а не
ошибку SOCKS/транспорта — это подтверждает цепочку
`HTTP → grammers → SOCKS5 → tg-ws-proxy-rs → Telegram`.

## Git

`.gitignore` исключает `App/data/`, `target/`, `Tools/build/`, `Tools/toolchain/`.
`App` и `Release` можно не коммитить, если они публикуются только как релизные
ассеты.
