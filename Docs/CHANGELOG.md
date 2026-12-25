# Журнал изменений

## 2.1.3 — 2026-12-26

- Исправлены переносы строк в rich HTML-сообщениях: Telegram считает
  обычные `\n` пробелами и склеивал абзацы/строки в один. Теперь мост
  заменяет переносы вне `<pre>` и `<table>` на `<br>`, поэтому верхняя
  часть сообщения снова отображается построчно и с пустыми строками,
  как в классическом HTML Bot API.
- Таблица при этом остаётся настоящей rich-таблицей с границами.

## 2.1.3 — 2026-12-26

- Поддержаны rich-сообщения Telegram для HTML-таблиц (`<table>`, `<tr>`,
  `<td>`, `<th>`, ...). Раньше grammers-парсер HTML превращал их в обычный
  текст и склеивал ячейки; теперь `sendMessage` и `editMessageText` при
  наличии таблицы отправляют rich HTML (`InputRichMessage::html`), и
  Telegram рисует таблицу с границами.
- Для `editMessageText` rich-редактирование выполняется напрямую через
  `messages.editMessage` (в grammers 0.12 `Client::edit_message` пока не
  передаёт поле `rich_message`).
- В лог `editMessageText` добавлен признак `rich=true/false`.

## 2.1.3 — 2026-12-25

- Исправлен повтор старых обновлений Telegram после каждого перезапуска
  службы: состояние обновлений grammers теперь сохраняется после каждого
  полученного обновления (`UpdateStream::sync_update_state`). Раньше в
  сессии навсегда оставалось состояние с первого запуска, и Telegram при
  каждом старте заново присылал старые сообщения/нажатия, из-за чего
  Home Assistant повторно запускал автоматизации (например, «Вода:
  корректировка показаний»).
- Старые файлы сессий без признака синхронизированного состояния
  игнорируют устаревшее состояние обновлений при первом запуске 2.1.3,
  поэтому однократного повтора старых сообщений после обновления тоже не
  будет.

## 2.1.3 — 2026-12-25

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
