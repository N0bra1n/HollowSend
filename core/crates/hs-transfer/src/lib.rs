//! Streaming chunked file transfer engine, backpressure, cancellation,
//! resume support, and BLAKE3 integrity verification.

use std::collections::HashMap;
use std::future::Future;
use std::path::{Path, PathBuf};
use std::time::Instant;

use hs_network::{
    NetworkError, read_chunk_bytes, read_control_frame, write_chunk_bytes, write_control_frame,
};
use hs_protocol::{
    ControlMessage, DeviceInfo, FileEntry, MAX_CHUNK_BYTES, ProtocolError, ProtocolErrorCode,
    validate_relative_path,
};
use hs_security::StreamingHasher;
use serde::{Deserialize, Serialize};
use thiserror::Error;
use tokio::fs::{self, File, OpenOptions};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncSeekExt, AsyncWrite, AsyncWriteExt, SeekFrom};
use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;
use uuid::Uuid;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TransferDirection {
    Send,
    Receive,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TransferState {
    PendingApproval,
    Active,
    Paused,
    Completed,
    Cancelled,
    Failed,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TransferProgress {
    pub transfer_id: Uuid,
    pub direction: TransferDirection,
    pub peer_name: String,
    pub bytes_transferred: u64,
    pub total_bytes: u64,
    pub files_completed: u32,
    pub total_files: u32,
    pub bytes_per_sec: u64,
    pub state: TransferState,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
pub struct ChunkConfig {
    /// Chunk size in bytes (default: 256 KiB).
    pub chunk_size_bytes: usize,
    /// Bounded in-flight chunk queue depth for backpressure.
    pub max_in_flight_chunks: usize,
}

impl Default for ChunkConfig {
    fn default() -> Self {
        Self {
            chunk_size_bytes: 256 * 1024,
            max_in_flight_chunks: 8,
        }
    }
}

/// A local file scheduled for sending.
#[derive(Debug, Clone)]
pub struct OutgoingFile {
    pub relative_path: String,
    pub source_path: PathBuf,
}

/// An incoming transfer offer awaiting explicit user approval.
#[derive(Debug, Clone)]
pub struct IncomingTransferOffer {
    pub transfer_id: Uuid,
    pub peer: DeviceInfo,
    pub files: Vec<FileEntry>,
    pub total_bytes: u64,
}

#[derive(Debug, Error)]
pub enum TransferError {
    #[error("transfer cancelled")]
    Cancelled,
    #[error("transfer rejected by peer")]
    Rejected,
    #[error("integrity verification failed for file {0}")]
    IntegrityMismatch(u32),
    #[error("unexpected control message")]
    UnexpectedMessage,
    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),
    #[error("network error: {0}")]
    Network(#[from] NetworkError),
    #[error("protocol error: {0}")]
    Protocol(#[from] ProtocolError),
}

/// Streams a batch of files to a peer over an authenticated `AsyncRead + AsyncWrite` stream.
pub async fn send_transfer<S: AsyncRead + AsyncWrite + Unpin>(
    stream: &mut S,
    peer_name: &str,
    files: &[OutgoingFile],
    chunk_config: ChunkConfig,
    progress_tx: Option<&mpsc::Sender<TransferProgress>>,
    cancel: &CancellationToken,
) -> Result<Uuid, TransferError> {
    let transfer_id = Uuid::new_v4();
    let chunk_size = chunk_config.chunk_size_bytes.clamp(1024, MAX_CHUNK_BYTES);

    let mut entries = Vec::with_capacity(files.len());
    let mut total_bytes = 0u64;
    for (idx, item) in files.iter().enumerate() {
        let rel = validate_relative_path(&item.relative_path)?;
        let meta = fs::metadata(&item.source_path).await?;
        let size = meta.len();
        total_bytes = total_bytes.saturating_add(size);
        entries.push(FileEntry {
            file_id: idx as u32,
            relative_path: rel,
            size_bytes: size,
            blake3_hash: None,
        });
    }

    let total_files = entries.len() as u32;
    write_control_frame(
        stream,
        &ControlMessage::TransferOffer {
            transfer_id,
            files: entries.clone(),
            total_bytes,
        },
    )
    .await?;

    emit_progress(
        progress_tx,
        TransferProgress {
            transfer_id,
            direction: TransferDirection::Send,
            peer_name: peer_name.to_string(),
            bytes_transferred: 0,
            total_bytes,
            files_completed: 0,
            total_files,
            bytes_per_sec: 0,
            state: TransferState::PendingApproval,
        },
    )
    .await;

    let resume_map: HashMap<u32, u64> = tokio::select! {
        _ = cancel.cancelled() => {
            let _ = write_control_frame(stream, &ControlMessage::TransferCancel { transfer_id, reason: Some("cancelled".into()) }).await;
            return Err(TransferError::Cancelled);
        }
        msg = read_control_frame(stream) => {
            match msg? {
                ControlMessage::TransferAccept { transfer_id: tid, resume_offsets } if tid == transfer_id => {
                    resume_offsets.into_iter().collect()
                }
                ControlMessage::TransferDecline { .. } => return Err(TransferError::Rejected),
                ControlMessage::TransferCancel { .. } => return Err(TransferError::Cancelled),
                _ => return Err(TransferError::UnexpectedMessage),
            }
        }
    };

    let started = Instant::now();
    let mut bytes_transferred = 0u64;
    let mut files_completed = 0u32;
    let mut buf = vec![0u8; chunk_size];

    for (entry, outgoing) in entries.iter().zip(files.iter()) {
        if cancel.is_cancelled() {
            let _ = write_control_frame(
                stream,
                &ControlMessage::TransferCancel {
                    transfer_id,
                    reason: Some("cancelled".into()),
                },
            )
            .await;
            return Err(TransferError::Cancelled);
        }

        let mut file = File::open(&outgoing.source_path).await?;
        let resume_offset = resume_map
            .get(&entry.file_id)
            .copied()
            .unwrap_or(0)
            .min(entry.size_bytes);

        let mut file_hasher = StreamingHasher::new();
        if resume_offset > 0 {
            let mut remaining_prefix = resume_offset;
            while remaining_prefix > 0 {
                let to_read = (remaining_prefix as usize).min(buf.len());
                let n = file.read(&mut buf[..to_read]).await?;
                if n == 0 {
                    break;
                }
                file_hasher.update(&buf[..n]);
                remaining_prefix -= n as u64;
            }
            bytes_transferred = bytes_transferred.saturating_add(resume_offset);
        }

        let mut offset = resume_offset;
        while offset < entry.size_bytes {
            if cancel.is_cancelled() {
                let _ = write_control_frame(
                    stream,
                    &ControlMessage::TransferCancel {
                        transfer_id,
                        reason: Some("cancelled".into()),
                    },
                )
                .await;
                return Err(TransferError::Cancelled);
            }

            let n = file.read(&mut buf).await?;
            if n == 0 {
                break;
            }
            let chunk = &buf[..n];
            let chunk_blake3 = *blake3::hash(chunk).as_bytes();
            file_hasher.update(chunk);

            write_control_frame(
                stream,
                &ControlMessage::ChunkHeader {
                    transfer_id,
                    file_id: entry.file_id,
                    offset,
                    length: n as u32,
                    chunk_blake3,
                },
            )
            .await?;
            write_chunk_bytes(stream, chunk).await?;
            stream.flush().await?;

            tokio::select! {
                _ = cancel.cancelled() => {
                    let _ = write_control_frame(stream, &ControlMessage::TransferCancel { transfer_id, reason: Some("cancelled".into()) }).await;
                    return Err(TransferError::Cancelled);
                }
                ack = read_control_frame(stream) => {
                    match ack? {
                        ControlMessage::ChunkAck { transfer_id: tid, file_id, .. }
                            if tid == transfer_id && file_id == entry.file_id => {}
                        ControlMessage::TransferCancel { .. } => return Err(TransferError::Cancelled),
                        _ => return Err(TransferError::UnexpectedMessage),
                    }
                }
            }

            offset += n as u64;
            bytes_transferred += n as u64;
            let elapsed = started.elapsed().as_secs_f64().max(0.001);
            emit_progress(
                progress_tx,
                TransferProgress {
                    transfer_id,
                    direction: TransferDirection::Send,
                    peer_name: peer_name.to_string(),
                    bytes_transferred,
                    total_bytes,
                    files_completed,
                    total_files,
                    bytes_per_sec: (bytes_transferred as f64 / elapsed) as u64,
                    state: TransferState::Active,
                },
            )
            .await;
        }

        write_control_frame(
            stream,
            &ControlMessage::FileComplete {
                transfer_id,
                file_id: entry.file_id,
                file_blake3: file_hasher.finalize(),
            },
        )
        .await?;
        files_completed += 1;
    }

    write_control_frame(stream, &ControlMessage::TransferComplete { transfer_id }).await?;
    let elapsed = started.elapsed().as_secs_f64().max(0.001);
    emit_progress(
        progress_tx,
        TransferProgress {
            transfer_id,
            direction: TransferDirection::Send,
            peer_name: peer_name.to_string(),
            bytes_transferred,
            total_bytes,
            files_completed,
            total_files,
            bytes_per_sec: (bytes_transferred as f64 / elapsed) as u64,
            state: TransferState::Completed,
        },
    )
    .await;

    Ok(transfer_id)
}

/// Receives an incoming transfer offer, prompts for explicit approval, streams
/// verified chunks to `.hs-part` files with resume support, and atomically finalizes.
pub async fn receive_transfer<S, F, Fut>(
    stream: &mut S,
    peer: &DeviceInfo,
    download_dir: &Path,
    approve_fn: F,
    progress_tx: Option<&mpsc::Sender<TransferProgress>>,
    cancel: &CancellationToken,
) -> Result<Vec<PathBuf>, TransferError>
where
    S: AsyncRead + AsyncWrite + Unpin,
    F: FnOnce(IncomingTransferOffer) -> Fut,
    Fut: Future<Output = bool>,
{
    let initial_msg = read_control_frame(stream).await?;
    receive_transfer_from_offer(
        stream,
        peer,
        download_dir,
        initial_msg,
        approve_fn,
        progress_tx,
        cancel,
    )
    .await
}

/// Receives an incoming transfer starting from an already-read `TransferOffer` frame.
pub async fn receive_transfer_from_offer<S, F, Fut>(
    stream: &mut S,
    peer: &DeviceInfo,
    download_dir: &Path,
    initial_msg: ControlMessage,
    approve_fn: F,
    progress_tx: Option<&mpsc::Sender<TransferProgress>>,
    cancel: &CancellationToken,
) -> Result<Vec<PathBuf>, TransferError>
where
    S: AsyncRead + AsyncWrite + Unpin,
    F: FnOnce(IncomingTransferOffer) -> Fut,
    Fut: Future<Output = bool>,
{
    let (transfer_id, files, total_bytes) = match initial_msg {
        ControlMessage::TransferOffer {
            transfer_id,
            files,
            total_bytes,
        } => (transfer_id, files, total_bytes),
        _ => return Err(TransferError::UnexpectedMessage),
    };

    let mut validated_paths = HashMap::with_capacity(files.len());
    let mut entry_map = HashMap::with_capacity(files.len());
    for entry in &files {
        match validate_relative_path(&entry.relative_path) {
            Ok(rel) => {
                validated_paths.insert(entry.file_id, rel);
                entry_map.insert(entry.file_id, entry.clone());
            }
            Err(e) => {
                let _ = write_control_frame(
                    stream,
                    &ControlMessage::Error {
                        code: ProtocolErrorCode::InvalidPath,
                        message: e.to_string(),
                    },
                )
                .await;
                return Err(e.into());
            }
        }
    }

    let offer = IncomingTransferOffer {
        transfer_id,
        peer: peer.clone(),
        files: files.clone(),
        total_bytes,
    };

    if !approve_fn(offer).await {
        write_control_frame(
            stream,
            &ControlMessage::TransferDecline {
                transfer_id,
                reason: Some("declined by user".into()),
            },
        )
        .await?;
        return Err(TransferError::Rejected);
    }

    let mut resume_offsets = Vec::new();
    let mut bytes_transferred = 0u64;
    for entry in &files {
        let rel = &validated_paths[&entry.file_id];
        let part_path = part_file_path(download_dir, rel);
        if let Ok(meta) = fs::metadata(&part_path).await {
            let existing = meta.len().min(entry.size_bytes);
            if existing > 0 {
                resume_offsets.push((entry.file_id, existing));
                bytes_transferred = bytes_transferred.saturating_add(existing);
            }
        }
    }

    write_control_frame(
        stream,
        &ControlMessage::TransferAccept {
            transfer_id,
            resume_offsets,
        },
    )
    .await?;

    let started = Instant::now();
    let total_files = files.len() as u32;
    let mut files_completed = 0u32;
    let mut saved_paths = Vec::with_capacity(files.len());
    let mut chunk_buf = Vec::new();

    loop {
        let msg = tokio::select! {
            _ = cancel.cancelled() => {
                let _ = write_control_frame(stream, &ControlMessage::TransferCancel { transfer_id, reason: Some("cancelled".into()) }).await;
                return Err(TransferError::Cancelled);
            }
            res = read_control_frame(stream) => res?,
        };

        match msg {
            ControlMessage::ChunkHeader {
                transfer_id: tid,
                file_id,
                offset,
                length,
                chunk_blake3,
            } if tid == transfer_id => {
                let rel = validated_paths
                    .get(&file_id)
                    .ok_or(TransferError::UnexpectedMessage)?;
                read_chunk_bytes(stream, length as usize, &mut chunk_buf).await?;

                let actual_hash = *blake3::hash(&chunk_buf).as_bytes();
                if actual_hash != chunk_blake3 {
                    let _ = write_control_frame(
                        stream,
                        &ControlMessage::Error {
                            code: ProtocolErrorCode::IntegrityMismatch,
                            message: format!("chunk hash mismatch for file {file_id}"),
                        },
                    )
                    .await;
                    return Err(TransferError::IntegrityMismatch(file_id));
                }

                let part_path = part_file_path(download_dir, rel);
                if let Some(parent) = part_path.parent() {
                    fs::create_dir_all(parent).await?;
                }
                let mut f = OpenOptions::new()
                    .create(true)
                    .truncate(false)
                    .write(true)
                    .read(true)
                    .open(&part_path)
                    .await?;
                f.seek(SeekFrom::Start(offset)).await?;
                f.write_all(&chunk_buf).await?;
                f.flush().await?;

                let next_offset = offset + length as u64;
                write_control_frame(
                    stream,
                    &ControlMessage::ChunkAck {
                        transfer_id,
                        file_id,
                        next_offset,
                    },
                )
                .await?;

                bytes_transferred += length as u64;
                let elapsed = started.elapsed().as_secs_f64().max(0.001);
                emit_progress(
                    progress_tx,
                    TransferProgress {
                        transfer_id,
                        direction: TransferDirection::Receive,
                        peer_name: peer.name.clone(),
                        bytes_transferred,
                        total_bytes,
                        files_completed,
                        total_files,
                        bytes_per_sec: (bytes_transferred as f64 / elapsed) as u64,
                        state: TransferState::Active,
                    },
                )
                .await;
            }
            ControlMessage::FileComplete {
                transfer_id: tid,
                file_id,
                file_blake3,
            } if tid == transfer_id => {
                let rel = validated_paths
                    .get(&file_id)
                    .ok_or(TransferError::UnexpectedMessage)?;
                let entry = &entry_map[&file_id];
                let part_path = part_file_path(download_dir, rel);
                let final_path = download_dir.join(rel);

                if entry.size_bytes == 0 {
                    if let Some(parent) = final_path.parent() {
                        fs::create_dir_all(parent).await?;
                    }
                    File::create(&final_path).await?;
                    let empty_hash = *blake3::hash(&[]).as_bytes();
                    if empty_hash != file_blake3 {
                        return Err(TransferError::IntegrityMismatch(file_id));
                    }
                } else {
                    let computed = hash_file_streaming(&part_path).await?;
                    if computed != file_blake3 {
                        return Err(TransferError::IntegrityMismatch(file_id));
                    }
                    if let Some(parent) = final_path.parent() {
                        fs::create_dir_all(parent).await?;
                    }
                    fs::rename(&part_path, &final_path).await?;
                }

                saved_paths.push(final_path);
                files_completed += 1;
            }
            ControlMessage::TransferComplete { transfer_id: tid } if tid == transfer_id => {
                let elapsed = started.elapsed().as_secs_f64().max(0.001);
                emit_progress(
                    progress_tx,
                    TransferProgress {
                        transfer_id,
                        direction: TransferDirection::Receive,
                        peer_name: peer.name.clone(),
                        bytes_transferred,
                        total_bytes,
                        files_completed,
                        total_files,
                        bytes_per_sec: (bytes_transferred as f64 / elapsed) as u64,
                        state: TransferState::Completed,
                    },
                )
                .await;
                break;
            }
            ControlMessage::TransferCancel { .. } => return Err(TransferError::Cancelled),
            _ => return Err(TransferError::UnexpectedMessage),
        }
    }

    Ok(saved_paths)
}

fn part_file_path(download_dir: &Path, relative_path: &str) -> PathBuf {
    download_dir.join(format!("{relative_path}.hs-part"))
}

async fn hash_file_streaming(path: &Path) -> Result<[u8; 32], std::io::Error> {
    let mut file = File::open(path).await?;
    let mut hasher = StreamingHasher::new();
    let mut buf = vec![0u8; 64 * 1024];
    loop {
        let n = file.read(&mut buf).await?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
    }
    Ok(hasher.finalize())
}

async fn emit_progress(tx: Option<&mpsc::Sender<TransferProgress>>, progress: TransferProgress) {
    if let Some(sender) = tx {
        let _ = sender.try_send(progress);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use hs_protocol::{DevicePlatform, PROTOCOL_VERSION};

    fn test_peer() -> DeviceInfo {
        DeviceInfo {
            device_id: Uuid::new_v4(),
            name: "Sender".to_string(),
            platform: DevicePlatform::Linux,
            protocol_version: PROTOCOL_VERSION,
            fingerprint: "fp".to_string(),
        }
    }

    #[tokio::test]
    async fn streaming_multi_file_transfer_and_resume() {
        let root = std::env::temp_dir().join(format!("hs-xfer-test-{}", Uuid::new_v4()));
        let src_dir = root.join("src");
        let dst_dir = root.join("dst");
        fs::create_dir_all(src_dir.join("nested")).await.unwrap();
        fs::create_dir_all(&dst_dir).await.unwrap();

        let payload_a: Vec<u8> = (0..150_000).map(|i| (i % 251) as u8).collect();
        let payload_b = b"small nested file".to_vec();
        let file_a = src_dir.join("big.bin");
        let file_b = src_dir.join("nested/note.txt");
        fs::write(&file_a, &payload_a).await.unwrap();
        fs::write(&file_b, &payload_b).await.unwrap();

        // Pre-seed a partial .hs-part file to verify resume support
        let partial_path = dst_dir.join("big.bin.hs-part");
        fs::write(&partial_path, &payload_a[..40_000])
            .await
            .unwrap();

        let (mut tx_stream, mut rx_stream) = tokio::io::duplex(64 * 1024);
        let cancel = CancellationToken::new();
        let peer = test_peer();

        let outgoing = vec![
            OutgoingFile {
                relative_path: "big.bin".to_string(),
                source_path: file_a,
            },
            OutgoingFile {
                relative_path: "nested/note.txt".to_string(),
                source_path: file_b,
            },
        ];

        let cfg = ChunkConfig {
            chunk_size_bytes: 16 * 1024,
            max_in_flight_chunks: 4,
        };

        let cancel_rx = cancel.clone();
        let dst_clone = dst_dir.clone();
        let recv_task = tokio::spawn(async move {
            receive_transfer(
                &mut rx_stream,
                &peer,
                &dst_clone,
                |_offer| async { true },
                None,
                &cancel_rx,
            )
            .await
        });

        send_transfer(&mut tx_stream, "Receiver", &outgoing, cfg, None, &cancel)
            .await
            .unwrap();
        let saved = recv_task.await.unwrap().unwrap();
        assert_eq!(saved.len(), 2);
        assert_eq!(fs::read(dst_dir.join("big.bin")).await.unwrap(), payload_a);
        assert_eq!(
            fs::read(dst_dir.join("nested/note.txt")).await.unwrap(),
            payload_b
        );

        let _ = fs::remove_dir_all(&root).await;
    }

    #[tokio::test]
    async fn receiver_rejection_returns_rejected_error() {
        let root = std::env::temp_dir().join(format!("hs-reject-test-{}", Uuid::new_v4()));
        fs::create_dir_all(&root).await.unwrap();
        let file = root.join("secret.txt");
        fs::write(&file, b"hello").await.unwrap();

        let (mut tx_stream, mut rx_stream) = tokio::io::duplex(16 * 1024);
        let cancel = CancellationToken::new();
        let peer = test_peer();

        let cancel_rx = cancel.clone();
        let dst = root.join("dst");
        let recv_task = tokio::spawn(async move {
            receive_transfer(
                &mut rx_stream,
                &peer,
                &dst,
                |_offer| async { false },
                None,
                &cancel_rx,
            )
            .await
        });

        let send_res = send_transfer(
            &mut tx_stream,
            "Receiver",
            &[OutgoingFile {
                relative_path: "secret.txt".to_string(),
                source_path: file,
            }],
            ChunkConfig::default(),
            None,
            &cancel,
        )
        .await;
        assert!(matches!(send_res, Err(TransferError::Rejected)));
        assert!(matches!(
            recv_task.await.unwrap(),
            Err(TransferError::Rejected)
        ));

        let _ = fs::remove_dir_all(&root).await;
    }

    #[tokio::test]
    async fn cancellation_aborts_active_transfer_cleanly() {
        let root = std::env::temp_dir().join(format!("hs-cancel-test-{}", Uuid::new_v4()));
        let src_dir = root.join("src");
        let dst_dir = root.join("dst");
        fs::create_dir_all(&src_dir).await.unwrap();
        fs::create_dir_all(&dst_dir).await.unwrap();

        let payload = vec![42u8; 512 * 1024];
        let file = src_dir.join("large.bin");
        fs::write(&file, &payload).await.unwrap();

        let (mut tx_stream, mut rx_stream) = tokio::io::duplex(32 * 1024);
        let cancel = CancellationToken::new();
        let peer = test_peer();

        let cancel_rx = cancel.clone();
        let recv_task = tokio::spawn(async move {
            receive_transfer(
                &mut rx_stream,
                &peer,
                &dst_dir,
                |_offer| async { true },
                None,
                &cancel_rx,
            )
            .await
        });

        cancel.cancel();
        let send_res = send_transfer(
            &mut tx_stream,
            "Receiver",
            &[OutgoingFile {
                relative_path: "large.bin".to_string(),
                source_path: file,
            }],
            ChunkConfig {
                chunk_size_bytes: 16 * 1024,
                max_in_flight_chunks: 4,
            },
            None,
            &cancel,
        )
        .await;

        assert!(matches!(send_res, Err(TransferError::Cancelled)));
        assert!(matches!(
            recv_task.await.unwrap(),
            Err(TransferError::Cancelled)
        ));
        let _ = fs::remove_dir_all(&root).await;
    }

    #[tokio::test]
    async fn receiver_rejects_malicious_traversal_offer() {
        let root = std::env::temp_dir().join(format!("hs-trav-test-{}", Uuid::new_v4()));
        let dst_dir = root.join("dst");
        fs::create_dir_all(&dst_dir).await.unwrap();

        let (mut tx_stream, mut rx_stream) = tokio::io::duplex(16 * 1024);
        let cancel = CancellationToken::new();
        let peer = test_peer();

        let offer = ControlMessage::TransferOffer {
            transfer_id: Uuid::new_v4(),
            files: vec![FileEntry {
                file_id: 0,
                relative_path: "../../etc/passwd".to_string(),
                size_bytes: 10,
                blake3_hash: None,
            }],
            total_bytes: 10,
        };
        write_control_frame(&mut tx_stream, &offer).await.unwrap();

        let recv_res = receive_transfer(
            &mut rx_stream,
            &peer,
            &dst_dir,
            |_offer| async { true },
            None,
            &cancel,
        )
        .await;
        assert!(matches!(
            recv_res,
            Err(TransferError::Protocol(ProtocolError::InvalidPath(_)))
        ));

        let err_frame = read_control_frame(&mut tx_stream).await.unwrap();
        assert!(matches!(
            err_frame,
            ControlMessage::Error {
                code: ProtocolErrorCode::InvalidPath,
                ..
            }
        ));
        let _ = fs::remove_dir_all(&root).await;
    }

    #[tokio::test]
    async fn multi_megabyte_streaming_transfer_succeeds() {
        let root = std::env::temp_dir().join(format!("hs-mb-test-{}", Uuid::new_v4()));
        let src_dir = root.join("src");
        let dst_dir = root.join("dst");
        fs::create_dir_all(&src_dir).await.unwrap();
        fs::create_dir_all(&dst_dir).await.unwrap();

        // 4 MiB streaming transfer with 128 KiB chunks
        let payload: Vec<u8> = (0..(4 * 1024 * 1024)).map(|i| (i % 251) as u8).collect();
        let file = src_dir.join("stream_4mb.bin");
        fs::write(&file, &payload).await.unwrap();

        let (mut tx_stream, mut rx_stream) = tokio::io::duplex(256 * 1024);
        let cancel = CancellationToken::new();
        let peer = test_peer();

        let cancel_rx = cancel.clone();
        let dst_clone = dst_dir.clone();
        let recv_task = tokio::spawn(async move {
            receive_transfer(
                &mut rx_stream,
                &peer,
                &dst_clone,
                |_offer| async { true },
                None,
                &cancel_rx,
            )
            .await
        });

        send_transfer(
            &mut tx_stream,
            "Receiver",
            &[OutgoingFile {
                relative_path: "stream_4mb.bin".to_string(),
                source_path: file,
            }],
            ChunkConfig {
                chunk_size_bytes: 128 * 1024,
                max_in_flight_chunks: 4,
            },
            None,
            &cancel,
        )
        .await
        .unwrap();

        let saved = recv_task.await.unwrap().unwrap();
        assert_eq!(saved.len(), 1);
        assert_eq!(
            fs::read(dst_dir.join("stream_4mb.bin")).await.unwrap(),
            payload
        );
        let _ = fs::remove_dir_all(&root).await;
    }
}
