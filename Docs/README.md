# TgBotBridge Rust — обзор

Этот каталог — самостоятельный Rust-форк проекта TgBotBridge. Оригинальный
проект (`G:\TgWs3proxy`) использует Python (Telethon + botproxybridge +
tg-ws-proxy) и не затрагивается.

## Зачем форк

- Убрать Python и дочерние интерпретаторы, снизить потребление ОЗУ.
- Использовать **grammers** — Rust-библиотеку MTProto от автора Telethon.
- Использовать **tg-ws-proxy-rs** — нативный Rust-порт tg-ws-proxy.
- Сохранить функциональность: HTTP Bot API → MTProto → WebSocket/Cloudflare.
- Сохранить GUI, трей, настройки, автозапуск и автообновление.

## Поток данных

1. Бот/Home Assistant отправляет HTTP-запрос на `http://<host>:8096/bot<TOKEN>/<method>`.
2. Встроенный axum-сервер разбирает JSON, form-urlencoded или multipart.
3. Для токена создаётся/используется grammers-клиент с JSON-сессией.
4. grammers подключается к Telegram через SOCKS5-порт `tg-ws-proxy-rs`
   (obfuscated Intermediate transport).
5. `tg-ws-proxy.exe` туннелирует MTProto через WebSocket/Cloudflare.
6. Ответ Telegram конвертируется в JSON Bot API и возвращается клиенту.

## Документация

- [ARCHITECTURE.md](ARCHITECTURE.md)
- [USER_GUIDE.md](USER_GUIDE.md)
- [BOT_API.md](BOT_API.md)
- [BUILD.md](BUILD.md)
- [COMPONENTS.md](COMPONENTS.md)
- [SECURITY.md](SECURITY.md)
- [CHANGELOG.md](CHANGELOG.md)
- [FUTURE_HOME_ASSISTANT.md](FUTURE_HOME_ASSISTANT.md)
