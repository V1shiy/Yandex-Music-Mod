# yandex-music-rs

**Яндекс Музыка на Rust: ~5 МБ вместо ~500 МБ.** Один нативный exe на 0.9 МБ вместо Electron (Node.js +
Chromium + 3–5 процессов): процесс хоста в простое занимает ~5 МБ (private bytes, ~39 МБ working set),
Electron-версия мода — 330 МБ сразу после старта и ~500 МБ в работе. Страницу рендерит системный
WebView2 Runtime, уже входящий в Windows, — без бандла Electron/Node в комплекте.

Нативный десктоп-клиент **Яндекс Музыки** на **Rust + Win32 FFI + WebView2 COM** без внешних crates (только `std`).
Заменяет оболочку Electron: фронтенд Яндекс Музыки (статика из `resources/app.asar`) отдаётся из WebView2
по адресу `https://music-application.localhost/` через `WebResourceRequested`.

## Скачать

Готовые сборки: [Releases](https://github.com/V1shiy/Yandex-Music-Mod/releases) →
`yandex-music-rs-5.113.2-win64.zip` — самодостаточный архив (`yandex-music-rs.exe` +
`WebView2Loader.dll` + `resources\app.asar`): распаковать в любую папку и запустить
`yandex-music-rs.exe`. Если YandexMusicMod уже установлен, достаточно `yandex-music-rs.exe` +
`WebView2Loader.dll` — `app.asar` подхватится из `%LOCALAPPDATA%\Programs\YandexMusicMod\resources\app.asar`.

## Устройство

- `src/asar.rs` — memory-mapped чтение `app.asar` (Next.js static export), роутинг запросов, подмена
  `yandexMusicMod/renderer.js` на встроенный PlusUnlocker (`src/plus_unlocker.js`), пустой
  `renderer.css`. Документы `.html`/`.txt` (RSC payload) на лету переписываются:
  `music-application://desktop` → `https://music-application.localhost`, чтобы `UrlInitializer` строил
  корректные `origin`/`href`/`tld` (`split(":")[0]` → `https`).
- `src/plus_unlocker.js` — порт `features/plus-unlocker` из YandexMusicMod 5.113.2, вшивается в бинарь
  через `include_str!` и отдаётся как `/yandexMusicMod/renderer.js` (все экспортированные HTML-страницы
  грузят этот путь из `<head>`, поэтому перехват `window.fetch` ставится до старта бандла Next.js):
  - `account/about` → `hasPlus = true`;
  - `editorial-promotion` → `promotions: []`, `proxy/plus-red-alert/v1/alerts` → `alerts: []`,
    `donation` → `donations: []`, `concerts` → `concerts: []` (если в настройках мода скрыт пункт меню);
  - `get-file-info` → рекламный `downloadInfo` подменяется реальным `downloadInfo` трека
    (`get-file-info` с HMAC-подписью, ключ — из `YM_HMAC_SECRET`, см. «Ключ подписи»; качество
    берётся из исходного ответа);
  - ответы `api.music.yandex.net/*` → у рекламных треков (`type === "music"`, есть `id`, `realId`,
    `coverUri`, `ogImage`) обложки чинятся через `/tracks?trackIds=...`;
  - `rotor/session/` → из сессии выбрасываются треки «Промокод Upgrade».
  Нативные запросы помощников (`getTrackUrl`/`getTracksInfo`) идут через сохранённый `window.fetch`
  в обход перехватчика, поэтому повторного входа в обработчик нет.
- `src/webview2.rs` — ручные COM-привязки (vtable-индексы сверены по `WebView2.h`, версия 1.0.3351.48):
  `ICoreWebView2_2::get_CookieManager` (слот 66), `ICoreWebView2Controller2::put_DefaultBackgroundColor`
  (слот 27), `ICoreWebView2EnvironmentOptions` (передача `AdditionalBrowserArguments`), cookie-менеджер.
- `src/ipc.rs` — IPC (`send`/`invoke`/window_*), OAuth-переписывание URL
  (`.../oauth` ↔ `music-application://desktop/oauth`), whitelist навигации, блок-лист телеметрии,
  санитайзер URL для лога.
- `src/main.rs` — окно Win32, трей, обработчики WebView2, диспетчеризация IPC/invoke, `--debug`.
- `src/preload.js` — `window.desktopEvents`, frameless-перетаскивание, заголовок окна на страницах Паспорта.
- `src/debug.rs`, `src/config.rs`, `src/crypto.rs`, `src/json.rs`, `src/tray.rs`, `src/single_instance.rs`.

## Авторизация и навигация

- Выходящий `redirect_uri` (`https://music-application.localhost/oauth?...`, в любом URL-кодировании)
  переписывается в `music-application://desktop/oauth?...`; входящий редирект
  `music-application://desktop/oauth#...` перехватывается и перенаправляется на локальный origin
  с сохранением query и hash.
- `GET_PASSPORT_LOGIN` (`yandex_login`) и `GET_YANDEX_UID` (`yandexuid`) читаются через
  `ICoreWebView2CookieManager::GetCookies`: сначала запрос всех cookies профиля (`uri = null`),
  затем последовательный обход `https://yandex.ru`, `https://passport.yandex.ru` и остальных TLD
  (`.com`, `.kz`, `.by`, `.uz`, `.net`). Коллбэк всегда резолвит invoke ровно один раз
  (`found` или `null`).
- Навигация: whitelist — любые `*.yandex.{ru,com,kz,by,uz,net}`, `*.ya.ru`, `*.yastatic.net`,
  локальный origin. Серверные редиректы (`get_IsRedirected = true`) не отменяются; навигации на
  неизвестные хосты во время входа (третьи IdP) остаются в окне; остальные неизвестные хосты
  открываются во внешнем браузере.
- Фоновые запросы: `yandex.ru/clck/*`, `mc.yandex.ru/*`, `log.strm.yandex.ru/*`,
  `strm.yandex.ru/ping`, `yandex.ru/ads/*`, `yandex.ru/an/*`,
  `api.music.yandex.net/dynamic-pages/trigger/*`, `api.music.yandex.net/lyric-views`,
  `api.acquisition-gwe.plus.yandex.net/*`, `api.events.plus.yandex.net/*`,
  `events.plus.yandex.net/*`, `plus.yandex.net/*` получают
  пустой `204`; у запросов к `https://api.music.yandex.net/*` удаляются заголовки
  `x-yandex-music-device` и `x-request-id`.
- WebView2 запускается с `--disable-web-security` и др. через
  `ICoreWebView2EnvironmentOptions::put_AdditionalBrowserArguments`.

## Запуск

Готовая сборка в `dist/`:

- `dist/yandex-music-rs.exe`
- `dist/WebView2Loader.dll` (должен лежать рядом с `.exe`)

Порядок поиска `app.asar`: `--asar <путь>` → `YM_ASAR_PATH` → `./resources/app.asar` / `./app.asar`
рядом с `.exe` → `%LOCALAPPDATA%\Programs\YandexMusicMod\resources\app.asar`.

## Флаг `--debug`

```
.\dist\yandex-music-rs.exe --debug
```

Пишет диагностику в `%LOCALAPPDATA%\YandexMusicRs\debug.log` (дописывает в конец файла):

- каждое IPC-сообщение (`send`/`invoke`: имя, тип; для `invoke` — также результат `found`/`null`);
- каждый invoke и его результат (без значений);
- каждую навигацию: URL без hash и без значений query-параметров, `redirected`, `user`, решение
  (`Allow`/`Deny`/`Redirect`);
- каждый запрос cookies: URI, количество, имена и домены (`name@domain`) — **значения cookies и
  токены не логируются**; заблокированные запросы телеметрии и удаление заголовков API.

Если приложение «висит на лоадере» или крутит вход — запустите с `--debug`, воспроизведите проблему
и пришлите `%LOCALAPPDATA%\YandexMusicRs\debug.log`. Для чистого старта можно удалить
`%LOCALAPPDATA%\YandexMusicRs\WebView2`.

## Самопроверка и сборка

Сборка offline (crates.io недоступен, внешних зависимостей нет):

```powershell
$env:PATH = "C:\Program Files\Rust stable GNU 1.100\bin;<WinLibs mingw64>\bin;$env:PATH"
$env:YM_HMAC_SECRET = "<ключ подписи>"   # чтобы работал обход рекламных треков (см. «Ключ подписи»)
cargo test --offline
cargo build --release --offline
# скопировать target\release\yandex-music-rs.exe в dist\
.\dist\yandex-music-rs.exe --self-test   # печатает SELF_TEST_OK
```

`--self-test` проверяет чтение `app.asar`, роутинг, подмену origin в HTML/RSC, встроенный PlusUnlocker
(отдаётся по `/yandexMusicMod/renderer.js`), OAuth-переписывание и загрузку `WebView2Loader.dll`.

## Обход подписки (PlusUnlocker)

`/yandexMusicMod/renderer.js` теперь не пустая заглушка: хост отдаёт встроенный `src/plus_unlocker.js`
— порт `features/plus-unlocker` из `YandexMusicMod 5.113.2` (перенос на чистый JS без React/axios):

- `api.music.yandex.net/account/about` → `hasPlus = true`;
- `/editorial-promotion` → `{ promotions: [] }`;
- `/proxy/plus-red-alert/v1/alerts` → `{ alerts: [] }`;
- `api.music.yandex.net/get-file-info` → рекламный `downloadInfo` заменяется реальным треком
  (`getTrackUrl`: HMAC-SHA256 через `crypto.subtle`, ключ — из `YM_HMAC_SECRET`, кодек/качество из
  исходного ответа, до 10 повторов при несовпадении `trackId`);
- `api.music.yandex.net/*` → `coverUri`/`ogImage` рекламных треков заменяются на обложки реальных треков
  (через `/tracks?trackIds=...&removeDuplicates=false&withProgress=true` без `Authorization`);
- `/donation` → `{ donations: [] }`; `/concerts` → `{ concerts: [] }` при скрытом пункте меню;
- `/rotor/session/` → из `sequence` выбрасываются треки «Промокод Upgrade».

Сопутствующее из мода, перенесённое в хост: блок-лист Plus-эндпоинтов
(`api.acquisition-gwe.plus.yandex.net`, `api.events.plus.yandex.net`, `events.plus.yandex.net`,
`plus.yandex.net` → `204`) и удаление `x-yandex-music-device`/`x-request-id` у `api.music.yandex.net`.
DRM и скачивание треков в обход подписки не реализованы (только то, что делает `plus-unlocker` в моде).

## Ключ подписи (`YM_HMAC_SECRET`)

Ключ HMAC-подписи `get-file-info` в репозитории не хранится: в `src/plus_unlocker.js` стоит
плейсхолдер `__YM_HMAC_SECRET__`, который хост подставляет при отдаче `/yandexMusicMod/renderer.js`:

- `YM_HMAC_SECRET` в окружении на момент запуска `yandex-music-rs.exe` (приоритет), иначе
- `YM_HMAC_SECRET` в окружении на момент сборки — значение вшивается в бинарь через `option_env!`.

Без ключа PlusUnlocker работает полностью, кроме подмены рекламных треков в `get-file-info`
(`getTrackUrl` возвращает ошибку «HMAC secret is not configured»). Ключ — публичный клиентский
ключ подписи desktop-приложения/мода (лежит в их `app.asar`), не учётный доступ.
