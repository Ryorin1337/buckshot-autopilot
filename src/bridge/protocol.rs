use std::collections::{HashMap, VecDeque};
use std::time::Instant;

use serde::{Deserialize, Serialize};

use crate::engine::{
    DealerSlot0, GameState, ItemCounts, ItemKey, SolveResult, TurnOwner, DEFAULT_THINK_TIME_MS,
    MAX_SHELLS,
};

pub const DEFAULT_BRIDGE_PORT: u16 = 28570;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BridgePhase {
    Disconnected,
    Idle,
    Menu,
    OtherScene,
    WaitingMatch,
    GrabItem,
    PlaceItem,
    PlayerTurn,
    StealItem,
    ShootChoice,
    DoubleOrNothing,
    DealerOrAnimating,
    MultiplayerBlocked,
}

impl BridgePhase {
    pub const fn label(self) -> &'static str {
        match self {
            BridgePhase::Disconnected => "未连接游戏",
            BridgePhase::Idle => "等待场景加载",
            BridgePhase::Menu => "主菜单（请进入单人模式）",
            BridgePhase::OtherScene => "过场 / 结算界面",
            BridgePhase::WaitingMatch => "等待开局 / 装弹",
            BridgePhase::GrabItem => "抽取桌面道具",
            BridgePhase::PlaceItem => "摆放道具到格子",
            BridgePhase::PlayerTurn => "我方回合 · 决策点",
            BridgePhase::StealItem => "肾上腺素 · 选目标立即使用",
            BridgePhase::ShootChoice => "霰弹枪已举起 · 选择开枪目标",
            BridgePhase::DoubleOrNothing => "无尽模式 · 加倍或撤离",
            BridgePhase::DealerOrAnimating => "庄家回合 / 动画中",
            BridgePhase::MultiplayerBlocked => "多人模式已强制拦截",
        }
    }

    /// 仅在我方真正需要做决策的阶段触发 Expectimax 计算，庄家动画与抽摆道具期间彻底暂停计算
    pub const fn should_solve(self) -> bool {
        matches!(
            self,
            BridgePhase::PlayerTurn | BridgePhase::StealItem | BridgePhase::ShootChoice
        )
    }
}

#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WireGameState {
    pub max_hp: u8,
    pub player_hp: u8,
    pub dealer_hp: u8,
    pub live: u8,
    pub blank: u8,
    #[serde(default)]
    pub known: Vec<u8>,
    #[serde(default)]
    pub is_inverted: bool,
    #[serde(default)]
    pub is_sawed: bool,
    #[serde(default)]
    pub dealer_cuff: u8,
    #[serde(default)]
    pub player_cuff: u8,
    #[serde(default)]
    pub turn: String,
    #[serde(default)]
    pub is_endless: bool,
    #[serde(default)]
    pub wire_cut_player: bool,
    #[serde(default)]
    pub wire_cut_dealer: bool,
    #[serde(default)]
    pub player_items: HashMap<String, u8>,
    #[serde(default)]
    pub dealer_items: HashMap<String, u8>,
}

impl WireGameState {
    pub fn to_engine_state(&self, fallback_endless: bool) -> GameState {
        let max_hp = self.max_hp.clamp(1, 6);
        let player_hp = self.player_hp.min(max_hp);
        let dealer_hp = self.dealer_hp.min(max_hp);
        let live = self.live.min(MAX_SHELLS as u8);
        let blank = self.blank.min((MAX_SHELLS as u8).saturating_sub(live));
        let total = (live as usize + blank as usize).min(MAX_SHELLS);

        let mut known = [0u8; MAX_SHELLS];
        let mut known_live = 0u8;
        let mut known_blank = 0u8;
        for (i, &v) in self.known.iter().take(total).enumerate() {
            if v == 1 && known_live < live {
                known[i] = 1;
                known_live += 1;
            } else if v == 2 && known_blank < blank {
                known[i] = 2;
                known_blank += 1;
            }
        }

        let mut player_items = ItemCounts::empty();
        for (k, &v) in &self.player_items {
            if let Some(key) = ItemKey::from_godot_name(k) {
                player_items.set(key, v.min(8));
            }
        }

        let mut dealer_items = ItemCounts::empty();
        for (k, &v) in &self.dealer_items {
            if let Some(key) = ItemKey::from_godot_name(k) {
                dealer_items.set(key, v.min(8));
            }
        }

        GameState {
            max_hp,
            player_hp,
            dealer_hp,
            live,
            blank,
            known,
            dealer_slot0: DealerSlot0::Unknown,
            is_inverted: self.is_inverted,
            is_sawed: self.is_sawed,
            dealer_cuff: self.dealer_cuff.min(2),
            player_cuff: self.player_cuff.min(2),
            turn: if self.turn == "dealer" {
                TurnOwner::Dealer
            } else {
                TurnOwner::Player
            },
            is_endless: self.is_endless || fallback_endless,
            wire_cut_player: self.wire_cut_player,
            wire_cut_dealer: self.wire_cut_dealer,
            player_items,
            dealer_items,
        }
    }
}

#[derive(Clone, Debug, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum WireMessage {
    Hello {
        #[serde(rename = "gameVersion", default)]
        game_version: String,
    },
    Snapshot {
        phase: BridgePhase,
        #[serde(default)]
        scene: String,
        #[serde(rename = "mpBlocked", default)]
        mp_blocked: bool,
        #[serde(default)]
        endless: bool,
        #[serde(default)]
        state: Option<WireGameState>,
        #[serde(rename = "availablePlayerItems", default)]
        available_player_items: Vec<String>,
        #[serde(rename = "availableDealerItems", default)]
        available_dealer_items: Vec<String>,
        #[serde(rename = "doubleScore", default)]
        double_score: i64,
    },
    Event {
        message: String,
    },
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "cmd", rename_all = "snake_case")]
pub enum WireCommand {
    GrabItem,
    PlaceItem,
    UseItem { item: String },
    AdrenalineSteal { item: String },
    StealTarget { item: String },
    Shoot { target: String },
    ShootConfirm { target: String },
    DoubleOrNothing { accept: bool },
    CancelPending,
    SetBorderlessFullscreen { enabled: bool },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ControlMode {
    Manual,
    Auto,
}

#[derive(Clone, Debug)]
pub struct AutopilotConfig {
    pub mode: ControlMode,
    pub auto_delay_ms: u64,
    pub auto_grab_items: bool,
    /// 无尽模式是否根据 target_cash 自动点 YES（加倍）或 NO（撤离）
    pub auto_double_by_cash: bool,
    /// 目标奖金（美元）：当前奖金 < target_cash 自动点 YES，>= target_cash 自动点 NO
    pub target_cash: i64,
    /// 多核深搜思考时间上限（毫秒，默认 150ms）
    pub think_time_ms: u64,
    pub keep_borderless_fullscreen: bool,
}

impl Default for AutopilotConfig {
    fn default() -> Self {
        Self {
            mode: ControlMode::Manual,
            auto_delay_ms: 650,
            auto_grab_items: true,
            auto_double_by_cash: true,
            target_cash: 280_000,
            think_time_ms: DEFAULT_THINK_TIME_MS,
            keep_borderless_fullscreen: true,
        }
    }
}

#[derive(Clone, Debug)]
pub struct PendingAutoAction {
    pub label: String,
    pub command: WireCommand,
    pub scheduled_at: Instant,
    pub execute_at: Instant,
    pub phase: BridgePhase,
}

#[derive(Clone, Debug)]
pub struct LogEntry {
    pub text: String,
    pub is_warn: bool,
}

#[allow(dead_code)]
pub struct SharedBridgeState {
    pub connected: bool,
    pub game_version: String,
    pub phase: BridgePhase,
    pub scene: String,
    pub mp_blocked: bool,
    pub endless: bool,
    pub double_score: i64,
    pub game_state: Option<GameState>,
    pub available_player_items: Vec<String>,
    pub available_dealer_items: Vec<String>,
    pub solve_result: Option<SolveResult>,
    pub config: AutopilotConfig,
    pub pending_auto: Option<PendingAutoAction>,
    pub last_executed_label: Option<String>,
    pub logs: VecDeque<LogEntry>,
    pub bridge_port: u16,
}

impl SharedBridgeState {
    pub fn new(bridge_port: u16) -> Self {
        let mut logs = VecDeque::with_capacity(40);
        logs.push_back(LogEntry {
            text: "仅限单人模式运行，请勿进入多人联机".into(),
            is_warn: true,
        });
        Self {
            connected: false,
            game_version: String::new(),
            phase: BridgePhase::Disconnected,
            scene: String::new(),
            mp_blocked: false,
            endless: false,
            double_score: 0,
            game_state: None,
            available_player_items: Vec::new(),
            available_dealer_items: Vec::new(),
            solve_result: None,
            config: AutopilotConfig::default(),
            pending_auto: None,
            last_executed_label: None,
            logs,
            bridge_port,
        }
    }

    pub fn push_log(&mut self, text: impl Into<String>, is_warn: bool) {
        if self.logs.len() >= 32 {
            self.logs.pop_front();
        }
        self.logs.push_back(LogEntry {
            text: text.into(),
            is_warn,
        });
    }
}
