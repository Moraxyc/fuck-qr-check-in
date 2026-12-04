use std::{
    sync::{Arc, Mutex},
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

use dashmap::DashMap;
use rand::RngExt;
use subtle::ConstantTimeEq;
use tokio::sync::{broadcast, oneshot};

use crate::qr::{self, QrError};

const ROOM_ID_LEN: usize = 8;
const ROOM_ID_ALPHABET: &[u8] = b"23456789abcdefghjkmnpqrstuvwxyz";
const TOKEN_BYTES: usize = 32;

#[derive(Debug, Clone)]
pub struct RoomConfig {
    pub max_rooms: usize,
    pub idle_ttl: Duration,
    pub cleanup_interval: Duration,
    pub channel_capacity: usize,
}

impl Default for RoomConfig {
    fn default() -> Self {
        Self {
            max_rooms: 1024,
            idle_ttl: Duration::from_secs(600),
            cleanup_interval: Duration::from_secs(60),
            channel_capacity: 32,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct QrFrame {
    pub seq: u64,
    pub text: String,
    pub svg: String,
    pub updated_at_ms: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RoomStatus {
    pub viewers: usize,
    pub host_online: bool,
}

#[derive(Debug, Clone)]
pub enum RoomEvent {
    Qr(Arc<QrFrame>),
    Status(RoomStatus),
    Closed,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CreatedRoom {
    pub id: String,
    pub token: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CreateRoomError {
    LimitReached,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PublishOutcome {
    Updated(Arc<QrFrame>),
    Unchanged(Arc<QrFrame>),
    StaleHost,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PublishError {
    Qr(QrError),
}

struct RoomInner {
    latest: Option<Arc<QrFrame>>,
    next_seq: u64,
    viewers: usize,
    host_generation: u64,
    host_online: bool,
    host_shutdown: Option<oneshot::Sender<()>>,
    last_activity: Instant,
}

pub struct Room {
    id: String,
    token: String,
    state: Mutex<RoomInner>,
    tx: broadcast::Sender<Arc<RoomEvent>>,
}

impl Room {
    fn new(id: String, token: String, channel_capacity: usize) -> Self {
        let (tx, _) = broadcast::channel(channel_capacity);
        Self {
            id,
            token,
            state: Mutex::new(RoomInner {
                latest: None,
                next_seq: 0,
                viewers: 0,
                host_generation: 0,
                host_online: false,
                host_shutdown: None,
                last_activity: Instant::now(),
            }),
            tx,
        }
    }

    pub fn id(&self) -> &str {
        &self.id
    }

    pub fn verify_token(&self, candidate: &str) -> bool {
        bool::from(self.token.as_bytes().ct_eq(candidate.as_bytes()))
    }

    pub fn latest_frame(&self) -> Option<Arc<QrFrame>> {
        self.state.lock().unwrap().latest.clone()
    }

    pub fn status(&self) -> RoomStatus {
        let inner = self.state.lock().unwrap();
        RoomStatus {
            viewers: inner.viewers,
            host_online: inner.host_online,
        }
    }

    /// Authenticate and attach a host connection. Any previously connected host is
    /// signaled to disconnect so page refreshes work seamlessly.
    pub fn attach_host(
        self: &Arc<Self>,
        candidate_token: &str,
    ) -> Option<(HostGuard, oneshot::Receiver<()>, RoomStatus, Option<u64>)> {
        if !self.verify_token(candidate_token) {
            return None;
        }

        let (shutdown_tx, shutdown_rx) = oneshot::channel();
        let (prev_shutdown, generation, status, latest_seq) = {
            let mut inner = self.state.lock().unwrap();
            let prev = inner.host_shutdown.replace(shutdown_tx);
            inner.host_generation += 1;
            inner.host_online = true;
            inner.last_activity = Instant::now();
            (
                prev,
                inner.host_generation,
                RoomStatus {
                    viewers: inner.viewers,
                    host_online: true,
                },
                inner.latest.as_ref().map(|f| f.seq),
            )
        };

        if let Some(prev) = prev_shutdown {
            let _ = prev.send(());
        }

        let _ = self.tx.send(Arc::new(RoomEvent::Status(status)));

        let guard = HostGuard {
            room: Arc::clone(self),
            generation,
        };
        Some((guard, shutdown_rx, status, latest_seq))
    }

    pub fn subscribe_events(&self) -> broadcast::Receiver<Arc<RoomEvent>> {
        self.tx.subscribe()
    }

    /// Attach a viewer and atomically capture the latest QR frame and room status.
    /// Subscribes before taking the state snapshot so no broadcast event is lost.
    pub fn attach_viewer(
        self: &Arc<Self>,
    ) -> (
        ViewerGuard,
        broadcast::Receiver<Arc<RoomEvent>>,
        RoomStatus,
        Option<Arc<QrFrame>>,
    ) {
        let rx = self.tx.subscribe();
        let (status, latest) = {
            let mut inner = self.state.lock().unwrap();
            inner.viewers += 1;
            (
                RoomStatus {
                    viewers: inner.viewers,
                    host_online: inner.host_online,
                },
                inner.latest.clone(),
            )
        };

        let _ = self.tx.send(Arc::new(RoomEvent::Status(status)));

        let guard = ViewerGuard {
            room: Arc::clone(self),
        };
        (guard, rx, status, latest)
    }

    pub fn publish_qr(
        &self,
        host_generation: u64,
        text: &str,
    ) -> Result<PublishOutcome, PublishError> {
        // Fast path: skip SVG rendering when payload matches the latest frame.
        {
            let mut inner = self.state.lock().unwrap();
            if inner.host_generation != host_generation {
                return Ok(PublishOutcome::StaleHost);
            }
            if let Some(latest) = inner.latest.as_ref().filter(|f| f.text == text).cloned() {
                inner.last_activity = Instant::now();
                return Ok(PublishOutcome::Unchanged(latest));
            }
        }

        let svg = qr::render_svg(text).map_err(PublishError::Qr)?;
        let updated_at_ms = now_unix_ms();

        let frame = {
            let mut inner = self.state.lock().unwrap();
            if inner.host_generation != host_generation {
                return Ok(PublishOutcome::StaleHost);
            }
            if let Some(latest) = inner.latest.as_ref().filter(|f| f.text == text).cloned() {
                inner.last_activity = Instant::now();
                return Ok(PublishOutcome::Unchanged(latest));
            }
            inner.next_seq += 1;
            let frame = Arc::new(QrFrame {
                seq: inner.next_seq,
                text: text.to_string(),
                svg,
                updated_at_ms,
            });
            inner.latest = Some(Arc::clone(&frame));
            inner.last_activity = Instant::now();
            frame
        };

        let _ = self.tx.send(Arc::new(RoomEvent::Qr(Arc::clone(&frame))));
        Ok(PublishOutcome::Updated(frame))
    }

    fn disconnect_host(&self, generation: u64) {
        let status = {
            let mut inner = self.state.lock().unwrap();
            if inner.host_generation != generation {
                return;
            }
            inner.host_online = false;
            inner.host_shutdown = None;
            inner.last_activity = Instant::now();
            RoomStatus {
                viewers: inner.viewers,
                host_online: false,
            }
        };
        let _ = self.tx.send(Arc::new(RoomEvent::Status(status)));
    }

    fn disconnect_viewer(&self) {
        let status = {
            let mut inner = self.state.lock().unwrap();
            inner.viewers = inner.viewers.saturating_sub(1);
            RoomStatus {
                viewers: inner.viewers,
                host_online: inner.host_online,
            }
        };
        let _ = self.tx.send(Arc::new(RoomEvent::Status(status)));
    }

    fn is_expired(&self, idle_ttl: Duration) -> bool {
        let inner = self.state.lock().unwrap();
        !inner.host_online && inner.last_activity.elapsed() >= idle_ttl
    }

    fn close(&self) {
        let _ = self.tx.send(Arc::new(RoomEvent::Closed));
    }
}

pub struct HostGuard {
    room: Arc<Room>,
    generation: u64,
}

impl HostGuard {
    pub fn generation(&self) -> u64 {
        self.generation
    }
}

impl Drop for HostGuard {
    fn drop(&mut self) {
        self.room.disconnect_host(self.generation);
    }
}

pub struct ViewerGuard {
    room: Arc<Room>,
}

impl Drop for ViewerGuard {
    fn drop(&mut self) {
        self.room.disconnect_viewer();
    }
}

pub struct RoomManager {
    rooms: DashMap<String, Arc<Room>>,
    config: RoomConfig,
}

impl RoomManager {
    pub fn new(config: RoomConfig) -> Arc<Self> {
        Arc::new(Self {
            rooms: DashMap::new(),
            config,
        })
    }

    pub fn config(&self) -> &RoomConfig {
        &self.config
    }

    pub fn create_room(&self) -> Result<CreatedRoom, CreateRoomError> {
        if self.rooms.len() >= self.config.max_rooms {
            // Reclaim expired rooms opportunistically before rejecting creation.
            self.prune_expired();
            if self.rooms.len() >= self.config.max_rooms {
                return Err(CreateRoomError::LimitReached);
            }
        }

        let token = generate_token();
        for _ in 0..16 {
            let id = generate_room_id();
            let room = Arc::new(Room::new(
                id.clone(),
                token.clone(),
                self.config.channel_capacity,
            ));
            let entry = self.rooms.entry(id.clone());
            if let dashmap::mapref::entry::Entry::Vacant(v) = entry {
                v.insert(room);
                return Ok(CreatedRoom { id, token });
            }
        }

        Err(CreateRoomError::LimitReached)
    }

    pub fn get(&self, id: &str) -> Option<Arc<Room>> {
        self.rooms.get(id).map(|r| Arc::clone(r.value()))
    }

    pub fn len(&self) -> usize {
        self.rooms.len()
    }

    pub fn is_empty(&self) -> bool {
        self.rooms.is_empty()
    }

    pub fn prune_expired(&self) -> usize {
        let ttl = self.config.idle_ttl;
        let expired_ids: Vec<String> = self
            .rooms
            .iter()
            .filter(|entry| entry.value().is_expired(ttl))
            .map(|entry| entry.key().clone())
            .collect();

        let mut removed = 0;
        for id in expired_ids {
            if let Some((_, room)) = self.rooms.remove_if(&id, |_, r| r.is_expired(ttl)) {
                room.close();
                removed += 1;
            }
        }
        removed
    }

    pub fn spawn_cleanup_task(self: &Arc<Self>) -> tokio::task::JoinHandle<()> {
        let manager = Arc::clone(self);
        let interval = manager.config.cleanup_interval;
        tokio::spawn(async move {
            let mut ticker = tokio::time::interval(interval);
            ticker.tick().await;
            loop {
                ticker.tick().await;
                let removed = manager.prune_expired();
                if removed > 0 {
                    tracing::debug!(removed, remaining = manager.len(), "pruned expired rooms");
                }
            }
        })
    }
}

fn generate_room_id() -> String {
    let mut rng = rand::rng();
    (0..ROOM_ID_LEN)
        .map(|_| {
            let idx = rng.random_range(0..ROOM_ID_ALPHABET.len());
            ROOM_ID_ALPHABET[idx] as char
        })
        .collect()
}

fn generate_token() -> String {
    let mut bytes = [0u8; TOKEN_BYTES];
    rand::rng().fill(&mut bytes);
    encode_base64url(&bytes)
}

fn encode_base64url(input: &[u8]) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";
    let mut out = String::with_capacity(input.len().div_ceil(3) * 4);
    for chunk in input.chunks(3) {
        let b0 = chunk[0] as u32;
        let b1 = chunk.get(1).copied().unwrap_or(0) as u32;
        let b2 = chunk.get(2).copied().unwrap_or(0) as u32;
        let n = (b0 << 16) | (b1 << 8) | b2;

        out.push(TABLE[((n >> 18) & 0x3f) as usize] as char);
        out.push(TABLE[((n >> 12) & 0x3f) as usize] as char);
        if chunk.len() > 1 {
            out.push(TABLE[((n >> 6) & 0x3f) as usize] as char);
        }
        if chunk.len() > 2 {
            out.push(TABLE[(n & 0x3f) as usize] as char);
        }
    }
    out
}

fn now_unix_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as u64
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn base64url_matches_rfc4648_vectors() {
        assert_eq!(encode_base64url(b""), "");
        assert_eq!(encode_base64url(b"f"), "Zg");
        assert_eq!(encode_base64url(b"fo"), "Zm8");
        assert_eq!(encode_base64url(b"foo"), "Zm9v");
        assert_eq!(encode_base64url(&[0xfb, 0xff, 0xfe]), "-__-");
    }

    #[test]
    fn dedup_and_stale_host_protection() {
        let mgr = RoomManager::new(RoomConfig::default());
        let created = mgr.create_room().unwrap();
        let room = mgr.get(&created.id).unwrap();

        let (host1, mut shutdown1, _, _) = room.attach_host(&created.token).unwrap();
        let PublishOutcome::Updated(f1) = room.publish_qr(host1.generation(), "hello").unwrap()
        else {
            panic!("expected updated");
        };
        assert_eq!(f1.seq, 1);

        let PublishOutcome::Unchanged(f2) = room.publish_qr(host1.generation(), "hello").unwrap()
        else {
            panic!("expected unchanged");
        };
        assert_eq!(f2.seq, 1);

        // Second host replaces first host.
        let (host2, _shutdown2, _, latest_seq) = room.attach_host(&created.token).unwrap();
        assert_eq!(latest_seq, Some(1));
        assert!(shutdown1.try_recv().is_ok());

        // Stale host cannot publish and dropping it keeps host_online true.
        assert_eq!(
            room.publish_qr(host1.generation(), "stale").unwrap(),
            PublishOutcome::StaleHost
        );
        drop(host1);
        assert!(room.status().host_online);

        drop(host2);
        assert!(!room.status().host_online);
    }

    #[test]
    fn enforces_max_rooms_and_prunes_expired() {
        let mgr = RoomManager::new(RoomConfig {
            max_rooms: 1,
            idle_ttl: Duration::from_millis(20),
            ..Default::default()
        });
        let first = mgr.create_room().unwrap();
        assert_eq!(mgr.create_room(), Err(CreateRoomError::LimitReached));

        std::thread::sleep(Duration::from_millis(30));
        // Opportunistic prune frees room when creating another.
        let second = mgr.create_room().unwrap();
        assert_ne!(first.id, second.id);
        assert!(mgr.get(&first.id).is_none());
        assert_eq!(mgr.len(), 1);
    }
}
