# Збірка HollowSend

## Передумови

- **Rust**: `rustc` і `cargo` (робочий простір використовує edition 2024; поточне середовище розробки — Rust 1.101.0).
- **Фронтенд Desktop**: Node.js і pnpm.
- **Збірка Tauri у Linux**: бібліотеки розробки WebKitGTK 4.1 та інші залежності Tauri для вашого дистрибутива. Перевірте `pkg-config --modversion webkit2gtk-4.1`.
- **Android**: Android SDK із platform/build tools для API 37. Застосунок має `minSdk 27`, `targetSdk 37` і байткод Java 11. Gradle налаштований запускати daemon на Java 25 через Foojay toolchain resolver. На Android 17+ HollowSend запитує runtime-дозвіл `ACCESS_LOCAL_NETWORK` під час запуску; без нього ОС блокує виявлення в LAN і TCP-підключення.

У репозиторії є Android native-бібліотеки для `arm64-v8a` та `x86_64`. Для їх повторної збірки потрібні Android NDK і `cargo-ndk`; Gradle не компілює їх автоматично.

## Швидка перевірка передачі в локальній мережі

1. Під'єднайте телефон і комп'ютер до тієї самої локальної мережі та запустіть HollowSend на обох пристроях. На Android 17+ надайте дозвіл локальної мережі в запиті; відмова вимикає виявлення й підключення в LAN.
2. На пристрої-відправнику згенеруйте запрошення. На іншому пристрої відскануйте QR-код камерою телефону або вставте посилання в Remote Connection.
3. Підтвердьте запит сполучення на пристрої-відправнику. Там же виберіть файл і натисніть **Send**; отримувач має прийняти передачу.

Сполучення й передача файлів послідовно пробують усі оголошені локальні IPv4-адреси з таймаутом підключення/автентифікації на кожну адресу. На Linux з `firewalld` застосунок один раз попросить дозвіл додати постійні правила для локального виявлення й TCP-порту `48722`; при наступних запусках пароль не запитується. Правила залишаються у firewall, коли застосунок закритий, але без запущеного HollowSend порт не приймає з'єднання. В інших firewall порт треба дозволити вручну. Для віддалених підключень між різними мережами запустіть `cargo run -p hs-signaling` на доступному хості та вкажіть `host:48730` у **Settings → Remote Signaling / Relay** на обох пристроях.

## Перевірки

На Linux запустіть із кореня репозиторію:

```bash
(cd desktop && pnpm install --frozen-lockfile)
./scripts/check-all.sh
```

Скрипт перевіряє форматування, тести й Clippy для Rust workspace, збирає фронтенд Desktop та збирає/тестує Android debug-варіант.

Окремі команди:

```bash
cargo fmt --check
cargo test --workspace
cargo clippy --workspace --all-targets -- -D warnings
(cd desktop && pnpm install --frozen-lockfile && pnpm build)
./gradlew :app:assembleDebug :app:testDebugUnitTest
```

Повний Tauri-пакет можна зібрати з `desktop/` командою `pnpm tauri build` після встановлення платформних залежностей. Для Windows потрібні тулчейн Rust MSVC і WebView2; збірку Windows у цьому проєкті ще не перевіряли.

## Пакети для розповсюдження

### Linux

Збудуйте AppImage із `desktop/`:

```bash
(cd desktop && pnpm tauri build --bundles appimage)
```

Пакет з'являється в `target/release/bundle/appimage/HollowSend_<version>_amd64.AppImage` у корені workspace. Значки для Linux згенеровані з `docs/images/logo.svg` і зберігаються в `desktop/src-tauri/icons/` (`32x32`, `64x64`, `128x128`, `128x128@2x` і `512x512` `icon.png`). Tauri встановлює їх у тему значків `hicolor` і `.desktop`-запис AppImage, а також вбудовує значок для вікна GTK і трею. На Arch Linux команда `pnpm tauri build --bundles pacman` також створює PKGBUILD і архів джерел у `target/release/bundle/pacman/`. Для пакетів Debian або RPM на машині збірки потрібні `dpkg-deb` або `rpmbuild`.

### Android

`./gradlew :app:assembleRelease` створює непідписаний release APK у `app/build/outputs/apk/release/app-release-unsigned.apk`. Перед розповсюдженням вирівняйте його через `zipalign` і підпишіть власним релізним ключем через `apksigner`. `assembleDebug` створює APK із налагоджувальним підписом для локального тестування; опубліковані тестові релізи використовують налагоджувальний ключ Android.
