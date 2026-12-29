<p align="center">
  <img src="docs/images/logo.svg" alt="Логотип HollowSend" width="128" />
</p>

<h1 align="center">HollowSend</h1>

<p align="center">
  Приватна P2P-передача файлів між Android і Desktop на базі спільного <strong>ядра Rust</strong>.
</p>

<p align="center">
  <a href="README.md">English</a> · <strong>Українська</strong>
</p>

## Стан проєкту

HollowSend активно розробляється. Репозиторій містить застосунок Android, десктопний застосунок Tauri 2, спільні Rust-крейти для мережі й передачі файлів та опційний сервер сигналізації для самостійного розгортання.

QR/посилання запрошення містять усі доступні локальні IPv4-адреси, а застосунки пробують їх по черзі. Це допомагає, коли пристрій має кілька мережевих інтерфейсів. Підключення все ще пряме: endpoint ретрансляції не інтегрований, тож мережі з обмеженнями NAT не підтримуються. Короткі коди в Android поки не працюють; збірку Desktop для Windows ще не перевіряли.

## Можливості

- **Виявлення пристроїв:** пошук у локальній мережі через mDNS/DNS-SD та UDP multicast/broadcast, а також ручне введення адреси.
- **Автентифіковане сполучення:** TLS-сесії з прив'язаною до каналу автентифікацією пристроїв Ed25519 і явним підтвердженням сполучення.
- **Запрошення в локальній мережі:** QR-коди й посилання містять кілька локальних адрес-кандидатів для спроби з'єднання.
- **Потокова передача:** обмежені чанки, події прогресу, скасування, зміщення для відновлення та перевірка цілісності BLAKE3.
- **Застосунок Android:** Kotlin, Jetpack Compose, foreground-сервіс передач, Storage Access Framework і JNI-зв'язок із ядром Rust.
- **Застосунок Desktop:** бекенд Tauri 2 з інтерфейсом React/TypeScript, нативними діалогами файлів, системним треєм і сповіщеннями.
- **Опційна сигналізація:** TCP-сервіс для короткоживучих одноразових кодів запрошень, який можна розгорнути самостійно. Його endpoint сирої TCP-ретрансляції ще не інтегрований у клієнти.

## Передумови

- Тулчейн Rust для workspace на edition 2024 (розробка ведеться з Rust 1.101.0).
- Node.js і pnpm для фронтенду Desktop.
- Android SDK platform/build tools для API 37; застосунок орієнтований на API 37 і підтримує API 27+. Gradle автоматично знаходить налаштований Java 25 daemon через Foojay toolchain resolver.
- Для збирання Tauri у Linux потрібні бібліотеки WebKitGTK 4.1 та інші залежності Tauri для вашого дистрибутива.

У репозиторії є Android native-бібліотеки для `arm64-v8a` та `x86_64`. Для їх повторної збірки потрібні Android NDK і `cargo-ndk`.

## Технології

- **Ядро:** Rust, Tokio, rustls, Ed25519, BLAKE3
- **Android:** Kotlin 2.2.10, Jetpack Compose, Material 3, JNI
- **Desktop:** Tauri 2, React 19, TypeScript, Vite
- **Збірка:** Gradle 9.6.0, Android Gradle Plugin 9.5.3, pnpm

## Збірка та перевірки

Встановіть залежності фронтенду Desktop, після чого запустіть Linux-орієнтований скрипт перевірок:

```bash
(cd desktop && pnpm install --frozen-lockfile)
./scripts/check-all.sh
```

Скрипт перевіряє форматування, тести й Clippy для Rust workspace, збирає фронтенд Desktop та Android debug-варіант і запускає unit-тести Android. Команди для окремих компонентів та платформні залежності наведені в [інструкціях зі збірки](docs/uk/BUILDING.md).

## Документація

- [Архітектура](docs/uk/ARCHITECTURE.md) · [Безпека](docs/uk/SECURITY.md) · [Протокол](docs/uk/PROTOCOL.md) · [Збірка](docs/uk/BUILDING.md) · [Участь у розробці](docs/uk/CONTRIBUTING.md) · [Дорожня карта](docs/uk/DEVELOPMENT_ROADMAP.md)
- English: [README](README.md) · [Architecture](docs/en/ARCHITECTURE.md) · [Security](docs/en/SECURITY.md) · [Protocol](docs/en/PROTOCOL.md) · [Building](docs/en/BUILDING.md) · [Contributing](docs/en/CONTRIBUTING.md) · [Roadmap](docs/en/DEVELOPMENT_ROADMAP.md)

## Зауваження щодо безпеки

Ключі ідентичності пристрою та файлове сховище довіри зберігаються локально без шифрування на рівні застосунку. Сигналізація працює через звичайний TCP, тому сервер бачить коди запрошень і метадані з'єднання. Перед розгортанням чи відкриттям сервера ознайомтеся з розділом [Безпека](docs/uk/SECURITY.md).
