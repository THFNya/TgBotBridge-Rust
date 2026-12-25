# TgBotBridge Rust

Репозиторий: https://github.com/THFNya/TgBotBridge-Rust

**HTTP Telegram Bot API → MTProto** для Windows — полностью нативный форк
[TgBotBridge](https://github.com/THFNya/TgBotBridge) без Python.

Приложение принимает HTTP-запросы Telegram Bot API от Home Assistant, aiogram,
`python-telegram-bot` и других клиентов, выполняет их через **grammers**
(Rust-библиотека MTProto от автора Telethon) и передаёт MTProto-трафик через
**tg-ws-proxy-rs** (Rust-порт `tg-ws-proxy`) с маршрутизацией через
WebSocket / Cloudflare.

```
Home Assistant / бот
        │ HTTP Bot API (http://host:8096/bot<TOKEN>/...)
        ▼
TgBotBridge.exe
  ├─ axum HTTP Bot API
  └─ grammers (MTProto, obfuscated Intermediate)
        │ SOCKS5 (127.0.0.1:10801)
        ▼
tg-ws-proxy.exe (tg-ws-proxy-rs)
        │ WebSocket / Cloudflare
        ▼
Telegram
```

## Отличия от оригинального TgBotBridge

- Нет Python, Telethon, `components.zip` и распаковки runtime.
- Bot API-мост встроен в `TgBotBridge.exe` (Rust + axum + grammers).
- `tg-ws-proxy-rs` поставляется отдельным нативным `tg-ws-proxy.exe` и
  обновляется из GitHub Releases `valnesfjord/tg-ws-proxy-rs`.
- Сессии grammers хранятся в JSON (`data/botbridge/sessions/*.session.json`).
- Сохранены GUI, трей, автозапуск, настройки, русский/английский интерфейс и
  автообновление приложения из GitHub Releases.
- Потребление ресурсов: два нативных процесса вместо Python-интерпретаторов.

## Возможности

- HTTP Bot API: `getMe`, `getUpdates`, `sendMessage`, `editMessageText`,
  `deleteMessage`, `sendPhoto`, `sendDocument`, `getFile`, `getChat`,
  `answerCallbackQuery`, `setMyCommands`, `getMyCommands`, `getWebhookInfo`,
  `deleteWebhook`, `setWebhook`, `close`, `logOut`.
- Проксирование MTProto через WebSocket / Cloudflare (`tg-ws-proxy-rs`).
- Автопроверка и обновление `tg-ws-proxy.exe` из релизов `valnesfjord/tg-ws-proxy-rs`.
- Автообновление самого TgBotBridge Rust из ZIP-архива последнего GitHub-релиза
  (константа `APP_REPO` в `src/update.rs`, по умолчанию `THFNya/TgBotBridge-Rust`).
- Русский язык по умолчанию, английский переключается в
  **Настройки → Общие → Язык интерфейса**.
- Автозапуск, трей, сворачивание в трей с полной выгрузкой GUI-процесса,
  журналы, автоперезапуск компонентов.
- Подробный лог Bot API (`sendMessage`/`editMessageText`/`getFile`) с `chat_id` и `message_id`.

## Быстрый старт

1. Запустите `App\TgBotBridge.exe` (Windows 10/11 x64, права администратора).
2. **Настройки → TG-WS-PROXY**: при необходимости измените порт MTProxy,
   SOCKS5-порт для grammers, DC IP, Cloudflare-домены.
3. **Настройки → Bot API**:
   - включите шлюз;
   - укажите `API ID` и `API hash` с https://my.telegram.org/apps;
   - добавьте токен бота от @BotFather;
   - сохраните и перезапустите.
4. Проверьте: `http://127.0.0.1:8096/health`.
5. В Home Assistant (интеграция Telegram Bot):
   - **«Конечная точка API»** = `http://<IP Windows-хоста>:8096`;
   - **«URL прокси»** = пусто.

Подробно: [Docs/BOT_API.md](Docs/BOT_API.md).

## Структура

```
App/                  готовая сборка (TgBotBridge.exe, tg-ws-proxy.exe, Docs, licenses)
Docs/                 документация
Licenses/             тексты лицензий
Release/              ZIP-архив для GitHub Release
Tools/
  dl/                 архив tg-ws-proxy-rs
  scripts/            build.ps1, prepare-app.ps1
src/                  исходники Rust
Cargo.toml
```

## Документация

- [Docs/README.md](Docs/README.md) — обзор
- [Docs/ARCHITECTURE.md](Docs/ARCHITECTURE.md) — архитектура и поток данных
- [Docs/USER_GUIDE.md](Docs/USER_GUIDE.md) — интерфейс и настройки
- [Docs/BOT_API.md](Docs/BOT_API.md) — методы Bot API и Home Assistant
- [Docs/BUILD.md](Docs/BUILD.md) — сборка и проверка
- [Docs/COMPONENTS.md](Docs/COMPONENTS.md) — компоненты и лицензии
- [Docs/SECURITY.md](Docs/SECURITY.md) — безопасность
- [Docs/CHANGELOG.md](Docs/CHANGELOG.md) — изменения
- [Docs/FUTURE_HOME_ASSISTANT.md](Docs/FUTURE_HOME_ASSISTANT.md) — заметка о
  будущем Python-форке для запуска внутри Home Assistant

## Статус и ограничения

- Версия **2.1.3** — Rust-форк оригинального TgBotBridge.
- Проверено: сборка, запуск GUI, запуск `tg-ws-proxy-rs`, SOCKS5-туннель
  grammers → Telegram (получен RPC-ответ Telegram), HTTP `/health`,
  обработка ошибок Bot API, юнит-тесты.
- Для полной проверки методов нужны реальные `api_id`/`api_hash` и токен бота;
  они не входят в репозиторий.
- `MarkdownV2` разбирается как Markdown (ограничение парсера grammers).
- Оригинальный проект `G:\TgWs3proxy` не изменялся.

## Лицензии

- Код TgBotBridge — MIT (`LICENSE`).
- grammers — MIT OR Apache-2.0 (`Licenses/grammers-LICENSE-*.txt`).
- tg-ws-proxy-rs — MIT (`Licenses/tg-ws-proxy-rs-LICENSE.txt`).
