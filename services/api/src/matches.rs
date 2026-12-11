use std::{
    collections::{HashMap, VecDeque},
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering},
    },
    time::Duration,
};

use axum::{
    Json, Router,
    extract::{
        State, WebSocketUpgrade,
        ws::{CloseFrame, Message, WebSocket},
    },
    http::{HeaderMap, StatusCode},
    response::IntoResponse,
    routing::get,
};
use futures_util::SinkExt;
use serde_json::{Value, json};
use tokio::{
    sync::{Mutex, mpsc},
    time::sleep,
};

use crate::{AppState, models::MatchConfigResponse};

const PROTOCOL_VERSION: i64 = 1;
const OUTBOUND_QUEUE_CAPACITY: usize = 64;
const ROOM_CODE_CHARACTERS: &[u8] = b"ABCDEFGHJKLMNPQRSTUVWXYZ23456789";
const MATCH_ACTIONS: [&str; 4] = [
    "extra_enemies",
    "tougher_enemies",
    "elemental_chance",
    "change_weather",
];
const ELEMENTS: [&str; 6] = ["AIR", "EARTH", "FIRE", "ICE", "LIGHTNING", "WATER"];

#[derive(Clone, Debug)]
enum ServerEvent {
    Protocol(Value),
    Promoted { room_code: String },
    Close(u16),
}

#[derive(Clone, Debug)]
struct Connection {
    id: u64,
    name: String,
    sender: mpsc::Sender<ServerEvent>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum MessageOutcome {
    Continue,
    Leave,
    MatchEnded,
}

#[derive(Debug)]
struct Room {
    code: String,
    host: Connection,
    guest: Option<Connection>,
    expiry_task: Option<tokio::task::JoinHandle<()>>,
}

#[derive(Debug)]
struct QueuedHost {
    connection: Connection,
}

#[derive(Debug, Default)]
struct MatchState {
    rooms: HashMap<String, Room>,
    queue: VecDeque<QueuedHost>,
}

#[derive(Clone)]
pub struct MatchManager {
    inner: Arc<Mutex<MatchState>>,
    next_connection_id: Arc<AtomicU64>,
    room_limit: usize,
    join_timeout: Duration,
}

impl MatchManager {
    pub fn new(room_limit: usize, join_timeout_seconds: f64) -> Self {
        Self {
            inner: Arc::new(Mutex::new(MatchState::default())),
            next_connection_id: Arc::new(AtomicU64::new(1)),
            room_limit,
            join_timeout: Duration::from_secs_f64(join_timeout_seconds),
        }
    }

    pub fn join_timeout_seconds(&self) -> f64 {
        self.join_timeout.as_secs_f64()
    }

    async fn host(
        self: &Arc<Self>,
        name: String,
        sender: mpsc::Sender<ServerEvent>,
    ) -> (u64, Option<String>, usize) {
        let connection = Connection {
            id: self.next_connection_id.fetch_add(1, Ordering::Relaxed),
            name,
            sender,
        };
        let connection_id = connection.id;
        let mut state = self.inner.lock().await;
        if state.rooms.len() < self.room_limit {
            let code = create_room_code(&state.rooms);
            state.rooms.insert(
                code.clone(),
                Room {
                    code: code.clone(),
                    host: connection,
                    guest: None,
                    expiry_task: None,
                },
            );
            drop(state);
            self.start_expiry_task(&code);
            return (connection_id, Some(code), 0);
        }

        state.queue.push_back(QueuedHost { connection });
        let position = state.queue.len();
        let queued = protocol("queued", json!({ "position": position }));
        try_send_regular(
            &state
                .queue
                .back()
                .expect("just queued host")
                .connection
                .sender,
            ServerEvent::Protocol(queued),
        );
        (connection_id, None, position)
    }

    async fn join(
        &self,
        sender: mpsc::Sender<ServerEvent>,
        code: &str,
        name: String,
    ) -> Result<u64, String> {
        let connection = Connection {
            id: self.next_connection_id.fetch_add(1, Ordering::Relaxed),
            name,
            sender,
        };
        let connection_id = connection.id;
        let mut state = self.inner.lock().await;
        let room = state
            .rooms
            .get_mut(code)
            .ok_or_else(|| "Room code not found.".to_string())?;
        if room.guest.is_some() {
            return Err("That room is already full.".to_string());
        }
        room.guest = Some(connection);
        if let Some(task) = room.expiry_task.take() {
            task.abort();
        }
        let host = &room.host;
        let guest = room.guest.as_ref().expect("guest just inserted");
        try_send_regular(
            &host.sender,
            ServerEvent::Protocol(protocol(
                "match_started",
                json!({
                    "room_code": room.code,
                    "player_id": "player1",
                    "opponent_name": guest.name,
                }),
            )),
        );
        try_send_regular(
            &guest.sender,
            ServerEvent::Protocol(protocol(
                "match_started",
                json!({
                    "room_code": room.code,
                    "player_id": "player2",
                    "opponent_name": host.name,
                }),
            )),
        );
        Ok(connection_id)
    }

    async fn cancel_queue(&self, connection_id: u64) -> bool {
        let mut state = self.inner.lock().await;
        let Some(index) = state
            .queue
            .iter()
            .position(|host| host.connection.id == connection_id)
        else {
            return false;
        };
        state.queue.remove(index);
        send_queue_positions(&state.queue);
        true
    }

    async fn handle_message(
        self: &Arc<Self>,
        room_code: &str,
        player_id: &str,
        message: Value,
    ) -> MessageOutcome {
        let Some(payload) = validate_message(&message) else {
            let _ = self
                .send_error_to_player(room_code, player_id, "Invalid protocol message.")
                .await;
            return MessageOutcome::Continue;
        };
        let message_type = message
            .get("type")
            .and_then(Value::as_str)
            .expect("validated type");
        match message_type {
            "action" => {
                self.handle_action(room_code, player_id, payload).await;
                MessageOutcome::Continue
            }
            "state_update" => {
                if self.handle_state(room_code, player_id, payload).await {
                    MessageOutcome::Continue
                } else {
                    MessageOutcome::Leave
                }
            }
            "match_ended" => {
                if self.handle_match_ended(room_code, player_id, payload).await {
                    MessageOutcome::Continue
                } else {
                    MessageOutcome::MatchEnded
                }
            }
            "leave" => MessageOutcome::Leave,
            _ => {
                self.send_error_to_player(room_code, player_id, "Unknown message type.")
                    .await;
                MessageOutcome::Continue
            }
        }
    }

    async fn handle_action(
        &self,
        room_code: &str,
        player_id: &str,
        payload: &serde_json::Map<String, Value>,
    ) -> bool {
        let action = payload.get("action").and_then(Value::as_str);
        let Some(action) = action.filter(|action| MATCH_ACTIONS.contains(action)) else {
            self.send_error_to_player(room_code, player_id, "Unknown multiplayer action.")
                .await;
            return true;
        };
        let element = payload.get("element").and_then(Value::as_str);
        if matches!(action, "elemental_chance" | "change_weather")
            && element.is_none_or(|element| !ELEMENTS.contains(&element))
        {
            self.send_error_to_player(room_code, player_id, "A valid element is required.")
                .await;
            return true;
        }
        if matches!(action, "extra_enemies" | "tougher_enemies")
            && payload.get("element").is_some_and(|value| !value.is_null())
        {
            self.send_error_to_player(room_code, player_id, "This action does not use an element.")
                .await;
            return true;
        }

        let state = self.inner.lock().await;
        let Some(room) = state.rooms.get(room_code) else {
            return true;
        };
        let Some((player, opponent)) = player_pair(room, player_id) else {
            self.send_error_locked(room, player_id, "Your opponent is not connected.");
            return true;
        };
        try_send_regular(
            &opponent.sender,
            ServerEvent::Protocol(protocol(
                "opponent_action",
                json!({ "action": action, "element": element }),
            )),
        );
        try_send_regular(
            &player.sender,
            ServerEvent::Protocol(protocol("action_accepted", json!({ "action": action }))),
        );
        true
    }

    async fn handle_state(
        &self,
        room_code: &str,
        player_id: &str,
        payload: &serde_json::Map<String, Value>,
    ) -> bool {
        let wave = payload.get("wave").and_then(Value::as_i64);
        let Some(wave) = wave.filter(|wave| *wave >= 0) else {
            self.send_error_to_player(room_code, player_id, "Wave must be a non-negative integer.")
                .await;
            return true;
        };
        let state = self.inner.lock().await;
        if let Some(room) = state.rooms.get(room_code) {
            if let Some((_, opponent)) = player_pair(room, player_id) {
                if !try_send_regular(
                    &opponent.sender,
                    ServerEvent::Protocol(protocol("opponent_state", json!({ "wave": wave }))),
                ) {
                    return false;
                }
            }
        }
        true
    }

    async fn handle_match_ended(
        self: &Arc<Self>,
        room_code: &str,
        player_id: &str,
        payload: &serde_json::Map<String, Value>,
    ) -> bool {
        if payload.get("result").and_then(Value::as_str) != Some("defeat") {
            self.send_error_to_player(room_code, player_id, "Invalid match result.")
                .await;
            return true;
        }
        let room = {
            let mut state = self.inner.lock().await;
            state.rooms.remove(room_code)
        };
        if let Some(room) = room {
            if let Some(task) = room.expiry_task {
                task.abort();
            }
            let (loser, winner) = match player_id {
                "player1" => (&room.host, room.guest.as_ref()),
                "player2" => (room.guest.as_ref().unwrap_or(&room.host), Some(&room.host)),
                _ => return true,
            };
            let _ = loser.sender.try_send(ServerEvent::Protocol(protocol(
                "match_ended",
                json!({ "result": "defeat" }),
            )));
            if let Some(winner) = winner {
                let _ = winner.sender.try_send(ServerEvent::Protocol(protocol(
                    "match_ended",
                    json!({ "result": "victory" }),
                )));
            }
        }
        self.promote_queued().await;
        false
    }

    async fn send_error_to_player(&self, room_code: &str, player_id: &str, detail: &str) {
        let state = self.inner.lock().await;
        if let Some(room) = state.rooms.get(room_code) {
            self.send_error_locked(room, player_id, detail);
        }
    }

    fn send_error_locked(&self, room: &Room, player_id: &str, detail: &str) {
        let connection = if player_id == "player1" {
            Some(&room.host)
        } else {
            room.guest.as_ref()
        };
        if let Some(connection) = connection {
            try_send_regular(
                &connection.sender,
                ServerEvent::Protocol(protocol("error", json!({ "message": detail }))),
            );
        }
    }

    async fn disconnect(
        self: &Arc<Self>,
        room_code: Option<&str>,
        player_id: Option<&str>,
        queued_connection_id: Option<u64>,
    ) {
        if let (Some(room_code), Some(player_id)) = (room_code, player_id) {
            let room = {
                let mut state = self.inner.lock().await;
                state.rooms.remove(room_code)
            };
            if let Some(room) = room {
                if let Some(task) = room.expiry_task {
                    task.abort();
                }
                let opponent = if player_id == "player1" {
                    room.guest.as_ref()
                } else {
                    Some(&room.host)
                };
                if let Some(opponent) = opponent {
                    try_send_regular(
                        &opponent.sender,
                        ServerEvent::Protocol(protocol("opponent_disconnected", json!({}))),
                    );
                }
                self.promote_queued().await;
            }
        } else if let Some(connection_id) = queued_connection_id {
            if self.cancel_queue(connection_id).await {
                return;
            }
            let room = {
                let mut state = self.inner.lock().await;
                let code = state
                    .rooms
                    .values()
                    .find_map(|room| (room.host.id == connection_id).then_some(room.code.clone()));
                code.and_then(|code| state.rooms.remove(&code))
            };
            if let Some(room) = room {
                if let Some(task) = room.expiry_task {
                    task.abort();
                }
                self.promote_queued().await;
            }
        }
    }

    async fn promote_queued(self: &Arc<Self>) {
        let mut new_rooms = Vec::new();
        {
            let mut state = self.inner.lock().await;
            while state.rooms.len() < self.room_limit && !state.queue.is_empty() {
                let queued = state.queue.pop_front().expect("queue not empty");
                let code = create_room_code(&state.rooms);
                state.rooms.insert(
                    code.clone(),
                    Room {
                        code: code.clone(),
                        host: queued.connection.clone(),
                        guest: None,
                        expiry_task: None,
                    },
                );
                let _ = queued.connection.sender.try_send(ServerEvent::Promoted {
                    room_code: code.clone(),
                });
                new_rooms.push(code);
            }
            send_queue_positions(&state.queue);
        }
        for code in new_rooms {
            self.start_expiry_task(&code);
        }
    }

    fn start_expiry_task(self: &Arc<Self>, room_code: &str) {
        let manager = Arc::clone(self);
        let room_code = room_code.to_string();
        let task_room_code = room_code.clone();
        let task = tokio::spawn(async move {
            sleep(manager.join_timeout).await;
            let room = {
                let mut state = manager.inner.lock().await;
                if state
                    .rooms
                    .get(&task_room_code)
                    .is_some_and(|room| room.guest.is_none())
                {
                    state.rooms.remove(&task_room_code)
                } else {
                    None
                }
            };
            if let Some(room) = room {
                try_send_regular(
                    &room.host.sender,
                    ServerEvent::Protocol(protocol(
                        "room_expired",
                        json!({ "message": "Room expired. No player joined." }),
                    )),
                );
                let _ = room.host.sender.try_send(ServerEvent::Close(1000));
                manager.promote_queued().await;
            }
        });
        let manager = Arc::clone(self);
        let code = room_code.clone();
        tokio::spawn(async move {
            let mut state = manager.inner.lock().await;
            if let Some(room) = state.rooms.get_mut(&code) {
                room.expiry_task = Some(task);
            } else {
                task.abort();
            }
        });
    }

    #[cfg(test)]
    async fn room_count(&self) -> usize {
        self.inner.lock().await.rooms.len()
    }
}

pub fn router() -> Router<AppState> {
    Router::new()
        .route("/api/v1/matches/config", get(match_config))
        .route("/api/v1/matches", get(multiplayer_match))
}

async fn match_config(State(state): State<AppState>) -> Json<MatchConfigResponse> {
    Json(MatchConfigResponse {
        join_timeout_seconds: state.matches.join_timeout_seconds(),
    })
}

async fn multiplayer_match(
    State(state): State<AppState>,
    headers: HeaderMap,
    socket: WebSocketUpgrade,
) -> impl IntoResponse {
    if !origin_is_allowed(headers.get("origin").and_then(|value| value.to_str().ok())) {
        return StatusCode::FORBIDDEN.into_response();
    }
    socket.on_upgrade(move |socket| multiplayer_socket(socket, state.matches.clone()))
}

async fn multiplayer_socket(mut socket: WebSocket, matches: Arc<MatchManager>) {
    let (outbound_sender, mut outbound_receiver) = mpsc::channel(OUTBOUND_QUEUE_CAPACITY);
    let mut queued_connection_id = None;
    let mut room_code = None;
    let mut player_id = None;

    let Some(Ok(message)) = socket.recv().await else {
        return;
    };
    let Some(handshake) = parse_text_message(message) else {
        let _ = send_protocol(&mut socket, error_protocol("Invalid handshake.")).await;
        let _ = socket.close().await;
        return;
    };
    let Some(payload) = validate_message(&handshake) else {
        let _ = send_protocol(&mut socket, error_protocol("Invalid handshake.")).await;
        let _ = socket.close().await;
        return;
    };
    let name = payload
        .get("player_name")
        .and_then(Value::as_str)
        .unwrap_or("Player")
        .trim()
        .chars()
        .take(32)
        .collect::<String>();
    let name = if name.is_empty() {
        "Player".to_string()
    } else {
        name
    };
    match handshake.get("type").and_then(Value::as_str) {
        Some("host") => {
            let (id, code, queued_position) = matches.host(name, outbound_sender.clone()).await;
            let _ = id;
            if let Some(code) = code {
                room_code = Some(code.clone());
                player_id = Some("player1".to_string());
                if send_protocol(
                    &mut socket,
                    protocol(
                        "room_created",
                        json!({ "room_code": code, "player_id": "player1" }),
                    ),
                )
                .await
                .is_err()
                {
                    matches.disconnect(Some(&code), Some("player1"), None).await;
                    return;
                }
            } else {
                queued_connection_id = Some(id);
                let _ = queued_position;
            }
        }
        Some("join") => {
            let Some(code) = payload
                .get("room_code")
                .and_then(Value::as_str)
                .map(|code| code.trim().to_uppercase())
                .filter(|code| !code.is_empty())
            else {
                let _ =
                    send_protocol(&mut socket, error_protocol("Enter a valid room code.")).await;
                let _ = socket.close().await;
                return;
            };
            match matches.join(outbound_sender.clone(), &code, name).await {
                Ok(id) => {
                    let _ = id;
                    room_code = Some(code);
                    player_id = Some("player2".to_string());
                }
                Err(detail) => {
                    let _ = send_protocol(&mut socket, error_protocol(&detail)).await;
                    let _ = socket
                        .send(Message::Close(Some(CloseFrame {
                            code: 1008,
                            reason: detail.into(),
                        })))
                        .await;
                    return;
                }
            }
        }
        _ => {
            let _ = send_protocol(
                &mut socket,
                error_protocol("Handshake type must be host or join."),
            )
            .await;
            let _ = socket.close().await;
            return;
        }
    }

    loop {
        tokio::select! {
            incoming = socket.recv() => {
                let Some(Ok(message)) = incoming else {
                    break;
                };
                if let Message::Ping(payload) = message {
                    if socket.send(Message::Pong(payload)).await.is_err() {
                        break;
                    }
                    continue;
                }
                if matches!(message, Message::Pong(_)) {
                    continue;
                }
                let Some(message) = parse_text_message(message) else {
                    break;
                };
                if queued_connection_id.is_some() {
                    if message.get("type").and_then(Value::as_str) == Some("leave") {
                        break;
                    }
                    let _ = send_protocol(
                        &mut socket,
                        error_protocol("Please wait until a match slot is available."),
                    ).await;
                    continue;
                }
                let (Some(code), Some(player)) = (room_code.as_deref(), player_id.as_deref()) else {
                    continue;
                };
                let outcome = matches.handle_message(code, player, message).await;
                if outcome != MessageOutcome::Continue {
                    if outcome == MessageOutcome::MatchEnded {
                        while let Ok(event) = outbound_receiver.try_recv() {
                            match event {
                                ServerEvent::Protocol(message) => {
                                    let _ = send_protocol(&mut socket, message).await;
                                }
                                ServerEvent::Close(code) => {
                                    let _ = socket.send(Message::Close(Some(CloseFrame {
                                        code,
                                        reason: "".into(),
                                    }))).await;
                                }
                                ServerEvent::Promoted { .. } => {}
                            }
                        }
                    }
                    if outcome == MessageOutcome::Leave {
                        let _ = socket.close().await;
                    }
                    break;
                }
            }
            event = outbound_receiver.recv() => {
                let Some(event) = event else {
                    break;
                };
                match event {
                    ServerEvent::Protocol(message) => {
                        if send_protocol(&mut socket, message).await.is_err() {
                            break;
                        }
                    }
                    ServerEvent::Promoted { room_code: promoted_code } => {
                        room_code = Some(promoted_code.clone());
                        player_id = Some("player1".to_string());
                        queued_connection_id = None;
                        if send_protocol(
                            &mut socket,
                            protocol(
                                "room_created",
                                json!({ "room_code": promoted_code, "player_id": "player1" }),
                            ),
                        )
                        .await
                        .is_err()
                        {
                            break;
                        }
                    }
                    ServerEvent::Close(code) => {
                        let _ = socket.send(Message::Close(Some(CloseFrame {
                            code,
                            reason: "".into(),
                        }))).await;
                        break;
                    }
                }
            }
        }
    }

    matches
        .disconnect(
            room_code.as_deref(),
            player_id.as_deref(),
            queued_connection_id,
        )
        .await;
}

fn validate_message(message: &Value) -> Option<&serde_json::Map<String, Value>> {
    if message.get("version")?.as_i64()? != PROTOCOL_VERSION {
        return None;
    }
    message.get("type")?.as_str()?;
    message.get("payload")?.as_object()
}

fn parse_text_message(message: Message) -> Option<Value> {
    match message {
        Message::Text(text) => serde_json::from_str(&text).ok(),
        Message::Binary(bytes) => serde_json::from_slice(&bytes).ok(),
        Message::Close(_) => None,
        Message::Ping(_) | Message::Pong(_) => None,
    }
}

async fn send_protocol(socket: &mut WebSocket, message: Value) -> Result<(), axum::Error> {
    socket
        .send(Message::Text(
            serde_json::to_string(&message)
                .expect("serializable protocol")
                .into(),
        ))
        .await
}

fn protocol(message_type: &str, payload: Value) -> Value {
    json!({ "version": PROTOCOL_VERSION, "type": message_type, "payload": payload })
}

fn error_protocol(detail: &str) -> Value {
    protocol("error", json!({ "message": detail }))
}

fn player_pair<'a>(room: &'a Room, player_id: &str) -> Option<(&'a Connection, &'a Connection)> {
    let guest = room.guest.as_ref()?;
    Some(if player_id == "player1" {
        (&room.host, guest)
    } else {
        (guest, &room.host)
    })
}

fn send_queue_positions(queue: &VecDeque<QueuedHost>) {
    for (index, host) in queue.iter().enumerate() {
        try_send_regular(
            &host.connection.sender,
            ServerEvent::Protocol(protocol("queue_status", json!({ "position": index + 1 }))),
        );
    }
}

fn try_send_regular(sender: &mpsc::Sender<ServerEvent>, event: ServerEvent) -> bool {
    if sender.capacity() <= 1 {
        return false;
    }
    sender.try_send(event).is_ok()
}

fn create_room_code(rooms: &HashMap<String, Room>) -> String {
    loop {
        let mut random = rand::rng();
        use rand::RngExt as _;
        let code = (0..6)
            .map(|_| {
                ROOM_CODE_CHARACTERS[random.random_range(0..ROOM_CODE_CHARACTERS.len())] as char
            })
            .collect::<String>();
        if !rooms.contains_key(&code) {
            return code;
        }
    }
}

pub fn origin_is_allowed(origin: Option<&str>) -> bool {
    let Some(origin) = origin else {
        return true;
    };
    if origin == "https://elemental-keep.armandev.co.uk"
        || origin == "http://localhost"
        || origin == "https://localhost"
    {
        return true;
    }

    let Ok(url) = reqwest::Url::parse(origin) else {
        return false;
    };
    matches!(url.scheme(), "http" | "https")
        && matches!(url.host_str(), Some("localhost" | "127.0.0.1"))
        && url.path() == "/"
        && url.query().is_none()
        && url.fragment().is_none()
}

pub fn origin_is_allowed_from_header(origin: &str) -> bool {
    origin_is_allowed(Some(origin))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn allows_only_approved_websocket_origins() {
        assert!(origin_is_allowed(Some(
            "https://elemental-keep.armandev.co.uk"
        )));
        assert!(origin_is_allowed(Some("http://localhost:5173")));
        assert!(origin_is_allowed(Some("http://127.0.0.1:8000")));
        assert!(!origin_is_allowed(Some("https://attacker.example")));
    }

    #[tokio::test]
    async fn promotes_queued_host_after_match_ends() {
        let manager = Arc::new(MatchManager::new(1, 10.0));
        let (first_sender, _first_receiver) = mpsc::channel(OUTBOUND_QUEUE_CAPACITY);
        let (second_sender, mut second_receiver) = mpsc::channel(OUTBOUND_QUEUE_CAPACITY);
        let (_, first_code, _) = manager.host("First".into(), first_sender).await;
        manager.host("Second".into(), second_sender).await;
        assert_eq!(
            manager
            .handle_message(
                first_code.as_deref().expect("room"),
                "player1",
                json!({ "version": 1, "type": "match_ended", "payload": { "result": "defeat" } }),
            )
            .await,
            MessageOutcome::MatchEnded
        );
        let events: Vec<_> = [
            second_receiver.try_recv(),
            second_receiver.try_recv(),
            second_receiver.try_recv(),
        ]
        .into_iter()
        .flatten()
        .collect();
        assert!(
            events
                .iter()
                .any(|event| matches!(event, ServerEvent::Promoted { .. }))
        );
        assert_eq!(manager.room_count().await, 1);
    }

    #[tokio::test]
    async fn queued_connection_disconnect_cleans_up_promoted_room() {
        let manager = Arc::new(MatchManager::new(1, 10.0));
        let (first_sender, _first_receiver) = mpsc::channel(OUTBOUND_QUEUE_CAPACITY);
        let (second_sender, _second_receiver) = mpsc::channel(OUTBOUND_QUEUE_CAPACITY);
        let (_, first_code, _) = manager.host("First".into(), first_sender).await;
        let (second_id, _, _) = manager.host("Second".into(), second_sender).await;

        manager
            .handle_message(
                first_code.as_deref().expect("room"),
                "player1",
                json!({ "version": 1, "type": "match_ended", "payload": { "result": "defeat" } }),
            )
            .await;
        manager.disconnect(None, None, Some(second_id)).await;

        assert_eq!(manager.room_count().await, 0);
    }

    #[tokio::test]
    async fn full_outbound_queue_rejects_state_flood() {
        let manager = Arc::new(MatchManager::new(1, 10.0));
        let (host_sender, _host_receiver) = mpsc::channel(OUTBOUND_QUEUE_CAPACITY);
        let (guest_sender, _guest_receiver) = mpsc::channel(OUTBOUND_QUEUE_CAPACITY);
        let (_, room_code, _) = manager.host("Host".into(), host_sender).await;
        manager
            .join(
                guest_sender,
                room_code.as_deref().expect("room"),
                "Guest".into(),
            )
            .await
            .unwrap();

        let mut outcome = MessageOutcome::Continue;
        for wave in 0..OUTBOUND_QUEUE_CAPACITY {
            outcome = manager
                .handle_message(
                    room_code.as_deref().expect("room"),
                    "player2",
                    json!({ "version": 1, "type": "state_update", "payload": { "wave": wave } }),
                )
                .await;
            if outcome == MessageOutcome::Leave {
                break;
            }
        }
        assert_eq!(outcome, MessageOutcome::Leave);
    }

    #[tokio::test]
    async fn match_result_is_queued_after_pending_state_events() {
        let manager = Arc::new(MatchManager::new(1, 10.0));
        let (host_sender, mut host_receiver) = mpsc::channel(OUTBOUND_QUEUE_CAPACITY);
        let (guest_sender, _guest_receiver) = mpsc::channel(OUTBOUND_QUEUE_CAPACITY);
        let (_, room_code, _) = manager.host("Host".into(), host_sender).await;
        let room_code = room_code.expect("room");
        manager
            .join(guest_sender, &room_code, "Guest".into())
            .await
            .unwrap();
        assert!(matches!(
            host_receiver.try_recv().unwrap(),
            ServerEvent::Protocol(_)
        ));

        manager
            .handle_message(
                &room_code,
                "player2",
                json!({ "version": 1, "type": "state_update", "payload": { "wave": 7 } }),
            )
            .await;
        manager
            .handle_message(
                &room_code,
                "player1",
                json!({ "version": 1, "type": "match_ended", "payload": { "result": "defeat" } }),
            )
            .await;

        let state = host_receiver.try_recv().unwrap();
        let result = host_receiver.try_recv().unwrap();
        assert!(
            matches!(state, ServerEvent::Protocol(ref message) if message["type"] == "opponent_state")
        );
        assert!(
            matches!(result, ServerEvent::Protocol(ref message) if message["type"] == "match_ended")
        );
    }
}
