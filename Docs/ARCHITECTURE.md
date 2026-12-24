# Архитектура

## Процессы

- **TgBotBridge.exe** — GUI (eframe/egui), менеджер процессов, встроенный
  HTTP-сервер Bot API (axum) и MTProto-клиент grammers.
- **tg-ws-proxy.exe** — нативный `tg-ws-proxy-rs` (v2.9.1), запускается
  дочерним процессом с `CREATE_NO_WINDOW` и привязкой к Windows Job Object
  (`JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE`).

## Компоненты Rust-приложения

| Модуль | Назначение |
|---|---|
| `src/main.rs` | точка входа, логирование, запуск GUI |
| `src/config.rs` | конфиг JSON, пути, валидация |
| `src/process.rs` | менеджер `tg-ws-proxy.exe` и встроенного моста |
| `src/runtime.rs` | копирование `tg-ws-proxy.exe` в `data/components` |
| `src/bridge/http.rs` | HTTP-сервер Bot API, разбор запросов, `/health`, `/file/bot...` |
| `src/bridge/methods.rs` | реализация методов Bot API |
| `src/bridge/convert.rs` | конвертация grammers Message/Update в JSON Bot API |
| `src/bridge/session.rs` | JSON-хранилище сессии grammers (без libsql) |
| `src/bridge/mod.rs` | пул ботов, запуск grammers-клиентов, очередь getUpdates |
| `src/ui/mod.rs` | интерфейс, вкладки, диалоги |
| `src/tray.rs` | иконка и меню трея |
| `src/autostart.rs` | задача Планировщика Windows |
| `src/update.rs` | автообновление приложения и `tg-ws-proxy-rs` |
| `src/i18n.rs` | русский/английский словарь |

## Сессии и чаты

- На каждый токен бота создаётся `FileSession` в
  `data/botbridge/sessions/<token_key>.session.json`.
- Сессия хранит DC-опции, auth-ключи, кэш пиров и состояние updates.
- При входе в бота используется `client.bot_sign_in(token, api_hash)`.
- Для отправки/получения чатов grammers использует `PeerRef` с `access_hash`.
  Пиры кэшируются из входящих обновлений; для неизвестного пользователя,
  который ни разу не писал боту, `getChat` вернёт `Bad Request: chat not found` —
  это ограничение Telegram, как и в оригинальном мосте.

## Транспорт

- grammers подключается к Telegram через `proxy_url =
  socks5://<socks_host>:<socks_port>`.
- `tg-ws-proxy-rs` слушает SOCKS5 (`--socks-enabled`) и принимает
  obfuscated2-транспорт; поэтому в grammers установлен
  `Obfuscated<Intermediate>`.
- SOCKS5-порт по умолчанию `127.0.0.1:10801`, MTProxy-порт — `127.0.0.1:1443`.
- Cloudflare-домены передаются в `tg-ws-proxy-rs` через `--cf-domain` и
  `--cf-worker-domain`.

## Жизненный цикл GUI

- `main.rs` держит `Backend` и `Tray` отдельно от `GuiApp`.
- При старте с `start_in_tray` eframe не запускается; главный поток ждёт
  события трея и прокачивает очередь сообщений Win32.
- При закрытии окна в трей или скрытии из трея `GuiApp` уничтожается,
  `eframe::run_native` возвращает управление, а фоновые службы продолжают
  работать. После выгрузки вызываются `pump_messages` и `trim_memory`.
- Повторный показ окна вызывает новый `eframe::run_native` (eframe 0.31
  поддерживает повторное использование event loop).

## Обновления

- Приложение: GitHub Releases `THFNya/TgBotBridge-Rust` (константа `APP_REPO`
  в `src/update.rs`; при публикации под другим репозиторием её нужно заменить).
  Скачивается ZIP последнего релиза, проверяется `TgBotBridge.exe` (MZ),
  файлы заменяются с сохранением `data/`, приложение перезапускается через
  PowerShell-скрипт с ожиданием PID.
- `tg-ws-proxy-rs`: GitHub Releases `valnesfjord/tg-ws-proxy-rs`, выбирается
  Windows x64 ZIP, извлекается `tg-ws-proxy.exe` в `data/components`.
