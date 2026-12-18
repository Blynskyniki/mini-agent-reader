# MAR · Mini Agent Reader

[![CI](https://github.com/Blynskyniki/mini-agent-reader/actions/workflows/ci.yml/badge.svg?branch=main)](https://github.com/Blynskyniki/mini-agent-reader/actions/workflows/ci.yml)
[![Release](https://img.shields.io/github/v/release/Blynskyniki/mini-agent-reader)](https://github.com/Blynskyniki/mini-agent-reader/releases/latest)
[![MIT](https://img.shields.io/badge/license-MIT-blue)](LICENSE)
[English](README.en.md)

**Браузер для ИИ-агентов, за работой которого можно наблюдать.**
Агент открывает сайт, находит элементы и работает с ними через MCP.
Человек видит ту же вкладку в Live View и в любой момент может взять управление.

[Скачать](#установка) · [Подключить агента](#подключение-через-mcp) · [Запустить демо](#live-view) · [Сравнить движки](#mar-chromium-и-browserd)

| После нажатия **Save** | Что приходит с сервера |
|---|---|
| **Агенту** | Одна изменённая строка с надписью `Saved` и новая версия страницы |
| **Человеку** | Обновление кнопки в окне Live View |

MAR хранит DOM и выполняет JavaScript сайта в QuickJS на сервере.
Браузер человека получает разрешённые узлы, стили и изображения, рассчитывает
вёрстку и рисует страницу. Скрипты сайта в Live View отключены.
Для управления модели хватает ссылок на элементы и коротких ответов в JSON.

## Установка

Скачайте архив для своей системы. Для Mac с Apple Silicon выбирайте ARM64.

| Система | x64 | ARM64 |
|---|---|---|
| Linux (glibc) | [x64](https://github.com/Blynskyniki/mini-agent-reader/releases/latest/download/mar-x86_64-unknown-linux-gnu.tar.gz) | [ARM64](https://github.com/Blynskyniki/mini-agent-reader/releases/latest/download/mar-aarch64-unknown-linux-gnu.tar.gz) |
| macOS | [x64](https://github.com/Blynskyniki/mini-agent-reader/releases/latest/download/mar-x86_64-apple-darwin.tar.gz) | [ARM64](https://github.com/Blynskyniki/mini-agent-reader/releases/latest/download/mar-aarch64-apple-darwin.tar.gz) |
| Windows | [x64](https://github.com/Blynskyniki/mini-agent-reader/releases/latest/download/mar-x86_64-pc-windows-msvc.tar.gz) | [ARM64](https://github.com/Blynskyniki/mini-agent-reader/releases/latest/download/mar-aarch64-pc-windows-msvc.tar.gz) |

Сравните SHA-256 архива с [контрольной суммой](https://github.com/Blynskyniki/mini-agent-reader/releases/latest/download/SHA256SUMS).
Для этого подойдут `sha256sum` в Linux, `shasum -a 256` в macOS и `Get-FileHash` в PowerShell.
Распакуйте архив и запустите из его каталога две команды.

```bash
./mar --version
./mar read https://example.com/ --no-js
```

В Windows используйте `.\mar.exe`. Вторая команда вернёт страницу в Markdown.
Дальше в примерах предполагается, что каталог с `mar` добавлен в `PATH`.

<details>
<summary>Сборка из исходников и выпуск бинарников</summary>

Для базовой сборки нужны стабильный Rust, Cargo и компилятор C.

```bash
git clone https://github.com/Blynskyniki/mini-agent-reader.git
cd mini-agent-reader
cargo build --locked --release
./target/release/mar --version
```

Для браузерного TLS добавьте `--features mar-cli/browser-tls`. Понадобятся CMake
и компилятор C++, в Windows x64 также NASM. Готовые сборки включают этот
режим, кроме Windows ARM64, где используется rustls.

Каждый пуш в `main` запускает [сборку релиза](.github/workflows/release.yml).
GitHub Actions проверяет запуск всех шести бинарников и публикует архивы
вместе с `SHA256SUMS`. [Обёртка Node.js](npm/) поддерживает `MAR_BINARY`
с абсолютным путём к установленному бинарнику.

</details>

## Подключение через MCP

Укажите абсолютный путь к распакованному файлу в конфигурации MCP-клиента.

```json
{
  "mcpServers": {
    "mar": {
      "command": "/absolute/path/to/mar",
      "args": ["mcp"]
    }
  }
}
```

Перезапустите клиент и дайте агенту задание.

> Открой ladcraft.ru, найди форму заказа демо и перечисли обязательные поля.
> Оставь форму открытой. Ничего не заполняй и не отправляй.

Такой конфиг запускает личную сессию агента. Для совместной работы
[создайте сессию в mar cloud](CLOUD.md#локальный-стенд-облачного-режима).
Передайте процессу `mar mcp` её `MAR_SESSION_URL` и `MAR_SESSION_KEY`,
а в браузере откройте ссылку `control` той же сессии. Ключи и ссылки
управления должны оставаться за пределами переписки с моделью.

## Что получает агент

Один инструмент `browser` сохраняет вкладку между вызовами. На странице
с тестовой формой агент ищет кнопку по названию.

```json
{"op":"find","query":"Save","compact":true}
```

Ответ содержит ссылку на элемент, его роль, подпись и область страницы.
Здесь и ниже идентификаторы сокращены для чтения.

```json
{"tab":1,"revision":1,"elements":[["d1-e14","button","Save",{"region":"d1-e7"}]]}
```

Агент отправляет клик с текущей версией страницы.

```json
{"op":"act","revision":1,"compact":true,"actions":[{"type":"click","ref":"d1-e14"}]}
```

Из ответа видно, что изменилась именно эта кнопка.

```json
{"ok":true,"tab":1,"base":1,"revision":2,"completed":1,"changed":[["d1-e14","button","Saved",{"region":"d1-e7"}]]}
```

Используйте полные `ref` из своей сессии. Обновляйте локальный снимок по
`changed` и `removed`. При `resync:true` или после возврата управления запросите
новый `snapshot`. Если `truncated:true`, страница может быть загружена частично.

| Задача | Вызов |
|---|---|
| Прочитать HTML без скриптов | `{"op":"open","url":"https://example.com/","no_js":true}` |
| Получить фрагмент Markdown | `{"op":"extract","limit":1200}` |
| Открыть интерактивную страницу | `{"op":"open","url":"https://ladcraft.ru/","compact":true}` |
| Показать до восьми элементов в видимой области | `{"op":"snapshot","viewport":true,"limit":8,"compact":true}` |
| Найти кнопку по всей странице | `{"op":"find","query":"Заказать демо","compact":true}` |

Режим `no_js` подходит для чтения. Чтобы действовать, заново откройте URL
без этого флага и получите свежие ссылки. В [записи сеанса на Ladcraft](examples/ladcraft-mcp.json)
можно проследить переход от поиска кнопки до открытия диалога.

## Live View

Из корня репозитория запустите локальный стенд с Python 3 и установленным MAR.
Для демо не нужны модель, токен API или доступ к внешнему сайту.

```bash
python3 bench/cloud.py --demo --count 1 --binary mar
```

1. Откройте первую ссылку из терминала. Вторая даёт только право просмотра.
2. После `ready` введите запрос `find` из примера выше. Подставьте полученные
   `ref` и `revision` в команду `act`. Кнопка в окне изменится с **Save** на **Saved**.
3. Нажмите **Взять управление**, измените поле **Search** и нажмите **Вернуть агенту**.
4. Введите `{"op":"snapshot"}`. В ответе будут новое значение и `control_returned:true`.
   Завершите стенд командой `quit`.

## MAR, Chromium и BrowserD

MAR подходит для большого числа открытых сессий, чтения и работы с формами.
Для приложений, зависящих от точной геометрии, Canvas или сложного браузерного
API, выбирайте Chromium либо BrowserD, сервис LadCraft на базе Playwright.

| Медиана на публичных сайтах | MAR | Chromium | BrowserD |
|---|---:|---:|---:|
| RSS дерева процессов | **60 МиБ** | 503 МиБ | 538 МиБ |
| Размер снимка для агента | **4,2 КБ** | 44,5 КБ | 16,6 КБ |
| Время до снимка и текста | 2,54 с | **0,45 с** | 1,81 с |

На 12 сайтах каждый движок нашёл контрольную фразу на 10. Медианы рассчитаны
по 11 ответам HTTP 200. Движки по-разному определяют готовность страницы
и возвращают снимки разной полноты. Время отрисовки у наблюдателя сюда не входит.

На локальном стенде **1 000 открытых сессий** MAR заняли суммарно 8,45 ГиБ RSS
рабочих процессов. При восьми параллельных запросах 95% команд выполнились
за 5,59 мс или быстрее. Это синтетические страницы на одной машине.

[Методика, 45 попыток агента и нагрузка](bench/2026-12-18-agent.md) · [Проверка отрисовки](bench/2026-12-18-live-view.md)

## Документация

- [Сессии, HTTP MCP, ключи и передача управления](CLOUD.md)
- [Команды, HTTP API и CDP](REFERENCE.md) · [Потоковое чтение](CLOUD.md#потоковое-чтение)
- [Ограничения движка](REFERENCE.md#чего-нет) и [безопасность](REFERENCE.md#безопасность)
- [Запуск бенчмарков](bench/README.md) и [история изменений](CHANGELOG.md)
