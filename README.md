# Источники для Aidoku: COM-X и Senkuro (.com)

В репозитории два источника:

- `ru.comx`: COM-X (com-x.life), описание ниже;
- `ru.senkurocom`: Senkuro через senkuro.com, описание в `sources/ru.senkurocom/README.md`.

## COM-X

Источник сайта [COM-X](https://com-x.life) для Aidoku на iOS. ID источника `ru.comx`, язык русский.

## Установка на iPhone

1. Открой Aidoku.
2. Настройки → Репозитории источников → Добавить.
3. Вставь адрес `https://<твой-логин-github>.github.io/<имя-репозитория>/`.
4. Открой Browse → Источники и установи COM-X.

Можно поставить один файл: скачай `ru.comx-v1.aix` из артефактов GitHub Actions и открой его через «Файлы» → «Поделиться» → Aidoku.

## Первый запуск

COM-X проверяет браузер перед показом страниц (редирект на `/_c`). Источник проходит эту проверку сам: открывает страницу в скрытом WebView Aidoku и ждёт cookie `__guard_trust`.

Если каталог не грузится:

1. Открой настройки источника COM-X.
2. Нажми «Пройти проверку COM-X».
3. Дождись главной страницы сайта. Окно закроется само.

## Зеркало ru.com-x.life

Если com-x.life не открывается (например, из России):

1. Настройки источника COM-X → пункт «Base URL» → `https://ru.com-x.life`.
2. Нажми «Пройти проверку ru.com-x.life».
3. Для закрытых глав нажми «Войти через ru.com-x.life».

Библиотека не теряется: адреса тайтлов на обоих зеркалах одинаковые. Сервер картинок в режиме «Автоматически» переключается вместе с зеркалом.

## Вход в аккаунт

Часть глав сайт показывает только после входа.

1. Настройки источника → «Войти в аккаунт COM-X».
2. Войди через форму сайта.
3. Окно закроется само, когда появятся cookies `dle_user_id` и `dle_password`.

Пароль вводится только на странице сайта. Источник его не видит и не хранит.

## Что умеет источник

- Каталог: «Популярное», «Обновления», «Новинки».
- Поиск по названию с пагинацией.
- Фильтры: сортировка, год, жанры, разделы, тип выпуска, статус. Жанры и остальные списки источник читает с сайта (`window.__XFILTER__`).
- Карточка: название, обложка, описание, авторы, жанры, статус, тип читалки.
- Главы из `window.__DATA__` на странице тайтла.
- Страницы главы из `window.__DATA__` на странице `/reader/{id}/{chapter}`. Картинки грузятся с `img.com-x.life` или `rus.com-x.life`. Сервер выбирается в настройках.
- Ссылки `com-x.life/{id}-....html` и `com-x.life/reader/{id}/{chapter}` открываются в Aidoku.

## Сборка

Сборка идёт в GitHub Actions (`.github/workflows/build.yml`): Rust, `wasm32-unknown-unknown`, `aidoku package`, `aidoku verify`, `aidoku build`. Результат публикуется в ветку `gh-pages`. Включи GitHub Pages для ветки `gh-pages` в настройках репозитория.

Локально:

```sh
rustup target add wasm32-unknown-unknown
cargo install --git https://github.com/Aidoku/aidoku-rs aidoku-cli
cd sources/ru.comx
aidoku package
aidoku verify package.aix
```

## Структура

```
sources/ru.comx/
  Cargo.toml
  src/lib.rs      функции Source, листинги, фильтры, deep links, вход
  src/net.rs      запросы, cookies, проверка браузера через WebView
  src/parser.rs   разбор HTML и window.__DATA__
  res/source.json
  res/filters.json
  res/settings.json
  res/icon.png
```
