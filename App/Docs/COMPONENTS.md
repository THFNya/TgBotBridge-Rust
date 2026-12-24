# Компоненты и лицензии

## TgBotBridge Rust (это приложение)

- Версия: **2.1.1**.
- Rust + egui/eframe, axum, tokio.
- Назначение: GUI, встроенный Bot API-шлюз, менеджер `tg-ws-proxy.exe`,
  автообновление, автозапуск, трей.
- Лицензия: MIT (`Licenses/TgBotBridge-LICENSE.txt`).

## grammers

- Версия: **0.12.0** (`grammers-client`, `grammers-mtsender`,
  `grammers-mtproto`, `grammers-session`, `grammers-tl-types`,
  `grammers-crypto`).
- Автор: Lonami (автор Telethon).
- Репозиторий: https://codeberg.org/Lonami/grammers
- Лицензия: MIT OR Apache-2.0.
- Назначение: MTProto-клиент, сессии, обновления, отправка/редактирование
  сообщений, загрузка/скачивание медиа.
- Транспорт: `Obfuscated<Intermediate>` через SOCKS5.

## tg-ws-proxy-rs

- Версия: **2.9.1**.
- Автор: valnesfjord.
- Репозиторий: https://github.com/valnesfjord/tg-ws-proxy-rs
- Лицензия: MIT (`Licenses/tg-ws-proxy-rs-LICENSE.txt`).
- Назначение: MTProto-прокси через WebSocket/Cloudflare + Telegram-only
  SOCKS5-вход.
- В сборке: `App\tg-ws-proxy.exe`, при первом запуске копируется в
  `App\data\components\tg-ws-proxy.exe`.
- Обновление: GitHub Releases `valnesfjord/tg-ws-proxy-rs`.

## Графические библиотеки

- `eframe` / `egui` 0.31 — MIT OR Apache-2.0.
- `axum`, `tokio`, `serde`, `serde_json`, `multer`, `url`, `sha2`, `ureq`,
  `zip` — MIT/Apache-2.0 (см. Cargo.lock).

## Python

Не используется.
