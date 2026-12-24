# Журнал изменений

## 2.1.0 — 2026-12-25

- GUI вынесен в отдельный дочерний процесс (`TgBotBridge.exe --ui`):
  при скрытии в трей дочерний процесс полностью завершается, поэтому
  OpenGL/egui-память и Commit Size освобождаются.
- Фоновый процесс хранит только `tg-ws-proxy.exe`, Bot API-мост, трей и
  менеджер процессов; при открытии окна из трея GUI-процесс создаётся заново.
- Обмен GUI ↔ фон идёт через локальный loopback IPC с токеном.
- Подробное логирование Bot API: `sendMessage`/`sendPhoto`/`sendDocument`
  пишут `chat_id` и возвращённый `message_id`, `editMessageText` пишет
  `chat_id`, `message_id` и результат, ошибки дополняются контекстом запроса.
- `getFile` логирует путь и размер скачанного файла.

## 2.0.1 — 2026-12-25

- SOCKS5-порт grammers по умолчанию изменён с `1080` на `10801`
  (порт `1080` часто зарезервирован Hyper-V/WSL/Docker в Windows).
- Окно GUI при сворачивании в трей теперь уничтожается, а не скрывается:
  при повторном открытии из трея окно создаётся заново.
- После выгрузки GUI выполняется очистка рабочих наборов/куч Windows
  (`SetProcessWorkingSetSize`, `HeapCompact`); при старте в трее окно
  eframe вообще не создаётся.
- В лог пишется `GUI unloaded to tray` / `GUI state dropped`.

## 2.0.0 — 2026-12-25

Первый Rust-форк TgBotBridge.

- Полностью Rust-реализация моста: axum HTTP Bot API + grammers MTProto.
- Интеграция `tg-ws-proxy-rs` v2.9.1 как нативного дочернего процесса;
  grammers подключается через локальный SOCKS5 (obfuscated Intermediate).
- Реализованы `getMe`, `getUpdates`, `sendMessage`, `editMessageText`,
  `deleteMessage`, `sendPhoto`, `sendDocument`, `getFile`, `getChat`,
  `answerCallbackQuery`, `setMyCommands`, `getMyCommands`, `getWebhookInfo`
  и stub-методы webhook/close/logOut.
- Актуальные ответы для python-telegram-bot 22.x / Home Assistant:
  поля `ChatFullInfo` (`accent_color_id`, `max_reaction_count`,
  `accepted_gift_types`), корректный `chat.type`, `message_id`, `caption` для
  вложений.
- JSON-сессии grammers без libsql.
- Автообновление приложения и `tg-ws-proxy-rs` из GitHub Releases.
- Русский и английский интерфейс.
- Сохранены GUI, трей, автозапуск и компактная упаковка.
