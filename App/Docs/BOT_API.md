# Bot API и Home Assistant

## Подключение Home Assistant

Интеграция **Telegram Bot**:

- **Конечная точка API**: `http://<IP Windows-хоста>:8096`
- **URL прокси**: пусто
- Токен бота — от @BotFather, добавлен в TgBotBridge → Bot API → Токены ботов.

## Поддерживаемые методы

| Метод | Ответ |
|---|---|
| `getMe` | `User` (`id`, `is_bot`, `first_name`, `username`, ...) |
| `getUpdates` | массив `Update` (message / callback_query), long polling |
| `sendMessage` | `Message` с `message_id`, `date`, `chat` (`id`, `type`, ...), `text` |
| `editMessageText` | `Message`; `MESSAGE_NOT_MODIFIED` считается успехом |
| `deleteMessage` | `true` |
| `sendPhoto` | `Message` (multipart upload) |
| `sendDocument` | `Message` (multipart upload) |
| `getFile` | `File` (`file_id`, `file_unique_id`, `file_path`, `file_size`) |
| `getChat` | `ChatFullInfo` с обязательными полями для PTB 22.x |
| `answerCallbackQuery` | `true` |
| `setMyCommands` | `true` |
| `getMyCommands` | массив `BotCommand` |
| `getWebhookInfo` | объект `WebhookInfo` |
| `deleteWebhook`, `setWebhook`, `close`, `logOut` | `true` |

## Актуальность для python-telegram-bot 22.x

- `getChat` возвращает:
  - `id`, `type`, `title`/`first_name`/`last_name`, `username`;
  - `accent_color_id: 0`;
  - `max_reaction_count: 11`;
  - `accepted_gift_types` со всеми обязательными булевыми полями.
- `sendMessage`, `editMessageText`, `sendPhoto`, `sendDocument` возвращают
  `Message`, где `chat` содержит обязательное поле `type`, а `date` — Unix
  timestamp.
- `getUpdates`: `message.chat` содержит `type`; вложения передают подписи в
  `caption`; ID групп/супергрупп/каналов нормализованы к формату Bot API.
- Ошибки возвращаются в формате Bot API:
  `{"ok":false,"error_code":400,"description":"Bad Request: ..."}`;
  для FloodWait добавляется `parameters.retry_after`.

## Ограничения

- `MarkdownV2` обрабатывается как обычный Markdown (парсер grammers).
- `sendVideo`, `sendAudio`, `sendVoice`, `sendAnimation`, `sendSticker`,
  `sendLocation`, `sendMediaGroup`, `editMessageCaption`, `editMessageMedia`,
  `editMessageReplyMarkup` не реализованы (как и в оригинальном мосте).
- `getChat` для пользователя, который ни разу не писал боту, вернёт
  `chat not found`: Telegram не отдаёт access_hash произвольного пользователя.
- Веб-версия Telegram и произвольный HTTPS не проксируются.

## Проверка

```powershell
curl http://127.0.0.1:8096/health
curl -X POST http://127.0.0.1:8096/bot<TOKEN>/getMe
curl -X POST http://127.0.0.1:8096/bot<TOKEN>/getChat -H "Content-Type: application/json" -d "{\"chat_id\":-100...}"
```
