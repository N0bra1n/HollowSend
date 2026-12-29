# Протокол HollowSend

## Фреймування

Керуючі фрейми використовують 4-байтовий беззнаковий big-endian префікс довжини, за яким іде UTF-8 JSON-повідомлення `ControlMessage` (обмежене `MAX_CONTROL_FRAME_BYTES = 1 MiB` у `hs-protocol` та перевірене в `hs-network::read_control_frame`).

## Керуючі повідомлення (`PROTOCOL_VERSION = 1`)

- `Hello`: Обмін `DeviceInfo` та 32-байтовим nonce.
- `TransferOffer`: Пропозиція передачі з `transfer_id`, провалідованим списком `FileEntry` і `total_bytes`.
- `TransferAccept` / `TransferDecline`: Явне рішення отримувача з опційними `resume_offsets`.
- `ChunkHeader` / `ChunkAck`: Метадані потокового чанку з BLAKE3-гешем чанку та підтвердженням зміщення.
- `FileComplete` / `TransferComplete`: Фінальна перевірка BLAKE3 файлу та завершення передачі.
- `TransferCancel` / `Error`: Скасування та типізовані помилки протоколу.

## Поточний стан реалізації

Серіалізація фреймів, валідація шляхів та обмежене читання/запис фреймів поверх асинхронних потоків реалізовані та покриті модульними тестами. Оркестрація живих TCP/TLS-сесій запланована на Етап 2.
