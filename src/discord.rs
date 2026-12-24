use crate::models::InstanceConfig;
use discord_rich_presence::{activity, DiscordIpc, DiscordIpcClient};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

const DEFAULT_CLIENT_ID: &str = "1585634425289445553";
const RETRY_INTERVAL: Duration = Duration::from_secs(15);

pub fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

fn truncate(text: &str, max_chars: usize) -> String {
    if text.chars().count() <= max_chars {
        text.to_string()
    } else {
        text.chars().take(max_chars).collect()
    }
}

pub struct DiscordPresence {
    client: DiscordIpcClient,
    connected: bool,
    playing: bool,
    desired: Option<(String, activity::Activity<'static>)>,
    last_push_key: Option<String>,
    last_attempt: Option<Instant>,
}

impl DiscordPresence {
    pub fn new() -> Self {
        let client_id = std::env::var("MC_LAUNCHER_DISCORD_APP_ID")
            .ok()
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| DEFAULT_CLIENT_ID.to_string());
        Self {
            client: DiscordIpcClient::new(client_id),
            connected: false,
            playing: false,
            desired: None,
            last_push_key: None,
            last_attempt: None,
        }
    }

    pub fn set_idle(&mut self, cfg: &InstanceConfig) {
        if self.playing {
            return;
        }
        self.update(cfg, None);
    }

    pub fn set_playing(&mut self, cfg: &InstanceConfig, started_ms: i64) {
        self.playing = true;
        self.update(cfg, Some(started_ms));
    }

    pub fn stop_playing(&mut self, cfg: Option<&InstanceConfig>) {
        self.playing = false;
        match cfg {
            Some(c) => self.update(c, None),
            None => self.clear(),
        }
    }

    pub fn clear(&mut self) {
        self.desired = None;
        self.last_push_key = None;
        if self.connected {
            if self.client.clear_activity().is_err() {
                self.connected = false;
            }
        }
    }

    pub fn tick(&mut self) {
        if self.connected || self.desired.is_none() {
            return;
        }
        if self
            .last_attempt
            .map(|t| t.elapsed() < RETRY_INTERVAL)
            .unwrap_or(false)
        {
            return;
        }
        self.push();
    }

    fn update(&mut self, cfg: &InstanceConfig, started_ms: Option<i64>) {
        let loader = cfg.loader.display_name();
        let key = format!(
            "{}|{}|{}|{}|{:?}",
            cfg.id, cfg.name, cfg.mc_version, loader, started_ms
        );
        if let Some((existing, _)) = &self.desired {
            if existing == &key {
                return;
            }
        }

        let name = if cfg.name.trim().is_empty() {
            "Minecraft".to_string()
        } else {
            cfg.name.trim().to_string()
        };
        let details = if started_ms.is_some() {
            format!("Играет в {}", truncate(&name, 100))
        } else {
            truncate(&name, 128)
        };
        let state = truncate(
            &format!(
                "Minecraft {} • {}",
                cfg.mc_version,
                cfg.loader.display_name()
            ),
            128,
        );
        let mut act = activity::Activity::new().details(details).state(state);
        if let Some(start) = started_ms {
            act = act.timestamps(activity::Timestamps::new().start(start));
        }
        self.desired = Some((key, act));
        self.push();
    }

    fn push(&mut self) {
        let Some((key, act)) = self.desired.clone() else {
            return;
        };
        if self.connected && self.last_push_key.as_deref() == Some(key.as_str()) {
            return;
        }
        self.last_attempt = Some(Instant::now());
        if !self.connected && self.client.connect().is_err() {
            self.last_push_key = None;
            return;
        }
        self.connected = true;
        if self.client.set_activity(act.clone()).is_ok() {
            self.last_push_key = Some(key);
            return;
        }
        self.connected = false;
        self.last_push_key = None;
        if self.client.connect().is_ok() {
            self.connected = true;
            if self.client.set_activity(act).is_ok() {
                self.last_push_key = Some(key);
                return;
            }
            self.connected = false;
        }
    }
}
