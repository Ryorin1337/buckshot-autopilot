use super::types::ItemKey;

/// 庄家使用肾上腺素偷取我方道具时的优先级
pub const DEALER_STEAL_PRIORITY: [ItemKey; 7] = [
    ItemKey::Saw,
    ItemKey::Cig,
    ItemKey::Mag,
    ItemKey::Cuff,
    ItemKey::Inv,
    ItemKey::Med,
    ItemKey::Beer,
];

/// 过期药生效概率常量（与 Steam 真游戏 MedicineManager.gd 一致：50% 回 2 血 / 50% 扣 1 血）
pub const MED_HEAL_PROB: f64 = 0.5;
pub const MED_HEAL_AMOUNT: u8 = 2;
pub const MED_DAMAGE_AMOUNT: u8 = 1;

/// 求解器默认节点预算（单测基准值）与实机默认多核深搜思考时间 (ms)
pub const DEFAULT_NODE_BUDGET: usize = 40_000;
pub const DEFAULT_THINK_TIME_MS: u64 = 350;

/// 跨轮次残局估值权重配置
pub struct HeuristicWeights {
    pub hp_diff_weight: f64,
    pub one_hp_penalty: f64,
    pub reload_first_mover_base: f64,
    pub mid_round_turn_bonus: f64,
    pub full_hp_cig_factor: f64,
    pub one_hp_med_factor: f64,
    pub full_hp_med_factor: f64,
    pub sigmoid_k: f64,
}

pub const HEURISTIC_WEIGHTS: HeuristicWeights = HeuristicWeights {
    hp_diff_weight: 3.4,
    one_hp_penalty: 0.55,
    reload_first_mover_base: 0.55,
    mid_round_turn_bonus: 0.22,
    full_hp_cig_factor: 0.55,
    one_hp_med_factor: 0.20,
    full_hp_med_factor: 0.35,
    sigmoid_k: 1.0,
};
