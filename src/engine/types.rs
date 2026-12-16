use serde::{Deserialize, Serialize};

pub const NUM_ITEMS: usize = 9;
pub const MAX_SHELLS: usize = 8;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ItemKey {
    Mag = 0,
    Saw = 1,
    Beer = 2,
    Cuff = 3,
    Cig = 4,
    Inv = 5,
    Adrenaline = 6,
    Med = 7,
    Phone = 8,
}

impl ItemKey {
    pub const ALL: [ItemKey; NUM_ITEMS] = [
        ItemKey::Mag,
        ItemKey::Saw,
        ItemKey::Beer,
        ItemKey::Cuff,
        ItemKey::Cig,
        ItemKey::Inv,
        ItemKey::Adrenaline,
        ItemKey::Med,
        ItemKey::Phone,
    ];

    pub const STEALABLE: [ItemKey; 8] = [
        ItemKey::Mag,
        ItemKey::Saw,
        ItemKey::Beer,
        ItemKey::Cuff,
        ItemKey::Cig,
        ItemKey::Inv,
        ItemKey::Med,
        ItemKey::Phone,
    ];

    #[inline]
    pub const fn index(self) -> usize {
        self as usize
    }

    pub const fn name(self) -> &'static str {
        match self {
            ItemKey::Mag => "放大镜",
            ItemKey::Saw => "手锯",
            ItemKey::Beer => "啤酒",
            ItemKey::Cuff => "手铐",
            ItemKey::Cig => "香烟",
            ItemKey::Inv => "逆转器",
            ItemKey::Adrenaline => "肾上腺素",
            ItemKey::Med => "过期药",
            ItemKey::Phone => "一次性手机",
        }
    }

    pub const fn short_name(self) -> &'static str {
        match self {
            ItemKey::Phone => "手机",
            other => other.name(),
        }
    }

    pub const fn godot_name(self) -> &'static str {
        match self {
            ItemKey::Mag => "magnifying glass",
            ItemKey::Saw => "handsaw",
            ItemKey::Beer => "beer",
            ItemKey::Cuff => "handcuffs",
            ItemKey::Cig => "cigarettes",
            ItemKey::Inv => "inverter",
            ItemKey::Adrenaline => "adrenaline",
            ItemKey::Med => "expired medicine",
            ItemKey::Phone => "burner phone",
        }
    }

    pub fn from_godot_name(s: &str) -> Option<ItemKey> {
        match s.trim().to_ascii_lowercase().as_str() {
            "magnifying glass" | "mag" => Some(ItemKey::Mag),
            "handsaw" | "saw" => Some(ItemKey::Saw),
            "beer" => Some(ItemKey::Beer),
            "handcuffs" | "cuff" => Some(ItemKey::Cuff),
            "cigarettes" | "cig" => Some(ItemKey::Cig),
            "inverter" | "inv" => Some(ItemKey::Inv),
            "adrenaline" => Some(ItemKey::Adrenaline),
            "expired medicine" | "med" => Some(ItemKey::Med),
            "burner phone" | "phone" => Some(ItemKey::Phone),
            _ => None,
        }
    }

    pub const fn heuristic_value(self) -> f64 {
        match self {
            ItemKey::Mag => 0.30,
            ItemKey::Saw => 0.38,
            ItemKey::Beer => 0.16,
            ItemKey::Cuff => 0.40,
            ItemKey::Cig => 0.26,
            ItemKey::Inv => 0.25,
            ItemKey::Adrenaline => 0.34,
            ItemKey::Med => 0.12,
            ItemKey::Phone => 0.15,
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct ItemCounts(pub [u8; NUM_ITEMS]);

#[allow(dead_code)]
impl ItemCounts {
    pub const fn empty() -> Self {
        Self([0; NUM_ITEMS])
    }

    #[inline]
    pub const fn get(&self, key: ItemKey) -> u8 {
        self.0[key.index()]
    }

    #[inline]
    pub fn set(&mut self, key: ItemKey, count: u8) {
        self.0[key.index()] = count;
    }

    #[inline]
    pub fn inc(&mut self, key: ItemKey) {
        self.0[key.index()] = self.0[key.index()].saturating_add(1);
    }

    #[inline]
    pub fn dec(&mut self, key: ItemKey) {
        self.0[key.index()] = self.0[key.index()].saturating_sub(1);
    }

    pub fn total(&self) -> u8 {
        self.0.iter().copied().sum()
    }
}

/// 庄家对第 1 发弹药的已知三态（仅引擎内部使用，严禁读取我方私有 known[]）
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum DealerSlot0 {
    #[default]
    Unknown = 0,
    Live = 1,
    Blank = 2,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum TurnOwner {
    #[default]
    Player = 0,
    Dealer = 1,
}

/// 单个弹槽在 UI 上的公平显示状态（区分直接观测与逻辑确切推断）
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SlotDisplay {
    Empty,
    KnownLive,
    KnownBlank,
    DeducedLive,
    DeducedBlank,
    Unknown,
}

/// 栈上 Copy 语义的紧凑游戏状态（零堆分配）
/// known[i]: 0 = 未知, 1 = 实弹, 2 = 空弹（仅表示我方视角已知信息，有效范围 0..live+blank）
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct GameState {
    pub max_hp: u8,
    pub player_hp: u8,
    pub dealer_hp: u8,
    pub live: u8,
    pub blank: u8,
    pub known: [u8; MAX_SHELLS],
    pub dealer_slot0: DealerSlot0,
    pub is_inverted: bool,
    pub is_sawed: bool,
    /// 手铐三态: 0 = 无, 1 = 已铐住（下轮跳过）, 2 = 冷却中（不可连铐）
    pub dealer_cuff: u8,
    pub player_cuff: u8,
    pub turn: TurnOwner,
    /// true = 无尽模式 (Double or Nothing); false = 剧情模式 (Story)
    pub is_endless: bool,
    /// 剧情第 3 局除颤器电线被剪断（无法回血）
    pub wire_cut_player: bool,
    pub wire_cut_dealer: bool,
    pub player_items: ItemCounts,
    pub dealer_items: ItemCounts,
}

impl GameState {
    pub const fn total_shells(&self) -> usize {
        (self.live as usize) + (self.blank as usize)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ShootTarget {
    Dealer,
    SelfTarget,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "lowercase")]
pub enum ActionKind {
    Shoot { target: ShootTarget },
    Item { item: ItemKey },
    Adrenaline { steal: ItemKey },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Action {
    pub kind: ActionKind,
    pub label: String,
    pub stochastic: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ActionOutcome {
    Shell { is_live: bool },
    Med { healed: bool },
    Phone { slot_index: usize, is_live: bool },
}

#[allow(dead_code)]
#[derive(Clone, Debug)]
pub struct OutcomeBranch {
    pub name: String,
    pub prob: f64,
    pub follow_up: Option<String>,
    pub val: f64,
    pub outcome: ActionOutcome,
}

#[allow(dead_code)]
#[derive(Clone, Debug)]
pub struct RankedAction {
    pub action: Action,
    pub ev: f64,
    pub truncated: bool,
    pub nodes_used: usize,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TerminalKind {
    Win,
    Loss,
    Reload,
}

#[allow(dead_code)]
#[derive(Clone, Debug)]
pub struct SolveResult {
    pub terminal: Option<TerminalKind>,
    pub state_ev: f64,
    pub ms: f64,
    pub nodes_visited: usize,
    pub depth_reached: u8,
    pub threads_used: usize,
    pub truncated: bool,
    pub slot0_live_prob: f64,
    pub ranked: Vec<RankedAction>,
    pub top_branches: Vec<OutcomeBranch>,
}
