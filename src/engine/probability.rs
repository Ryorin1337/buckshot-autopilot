use super::types::{DealerSlot0, GameState, SlotDisplay, TurnOwner, MAX_SHELLS};

pub const EPS: f64 = 1e-12;

#[inline]
pub fn count_known_shells(state: &GameState, start_index: usize) -> (u8, u8) {
    let total = state.total_shells().min(MAX_SHELLS);
    let mut known_live = 0u8;
    let mut known_blank = 0u8;
    let mut i = start_index;
    while i < total {
        match state.known[i] {
            1 => known_live += 1,
            2 => known_blank += 1,
            _ => {}
        }
        i += 1;
    }
    (known_live, known_blank)
}

/// 推算每个弹槽对玩家而言的公平显示状态（区分“直接看到”与“逻辑确切推断”）
/// 例如：2实2空、手机看到第2/3发为实弹 -> 第1发与第4发自动标为 DeducedBlank；
/// 若第1发同时处于盲逆转态 (is_inverted)，则第1发自动翻转标为 DeducedLive。
pub fn deduce_slot_display(state: &GameState) -> [SlotDisplay; MAX_SHELLS] {
    let mut out = [SlotDisplay::Empty; MAX_SHELLS];
    let total = state.total_shells().min(MAX_SHELLS);
    if total == 0 {
        return out;
    }

    let (known_live, known_blank) = count_known_shells(state, 0);
    let rem_live = state.live.saturating_sub(known_live);
    let rem_blank = state.blank.saturating_sub(known_blank);

    for i in 0..total {
        let base = match state.known[i] {
            1 => SlotDisplay::KnownLive,
            2 => SlotDisplay::KnownBlank,
            _ => {
                if rem_live == 0 && rem_blank > 0 {
                    SlotDisplay::DeducedBlank
                } else if rem_blank == 0 && rem_live > 0 {
                    SlotDisplay::DeducedLive
                } else {
                    SlotDisplay::Unknown
                }
            }
        };

        out[i] = if i == 0 && state.is_inverted {
            match base {
                SlotDisplay::KnownLive => SlotDisplay::KnownBlank,
                SlotDisplay::KnownBlank => SlotDisplay::KnownLive,
                SlotDisplay::DeducedLive => SlotDisplay::DeducedBlank,
                SlotDisplay::DeducedBlank => SlotDisplay::DeducedLive,
                other => other,
            }
        } else {
            base
        };
    }

    out
}

/// 真实第 1 发实弹概率（我方视角 & 物理结算）
#[inline]
pub fn get_true_slot0_live_prob(state: &GameState) -> f64 {
    let total = state.total_shells();
    if total == 0 {
        return 0.0;
    }

    let orig_prob = if state.known[0] != 0 {
        if state.known[0] == 1 { 1.0 } else { 0.0 }
    } else if state.dealer_slot0 != DealerSlot0::Unknown {
        if state.dealer_slot0 == DealerSlot0::Live { 1.0 } else { 0.0 }
    } else {
        let (known_live, known_blank) = count_known_shells(state, 1);
        let rem_live = state.live.saturating_sub(known_live) as f64;
        let rem_blank = state.blank.saturating_sub(known_blank) as f64;
        let rem_total = rem_live + rem_blank;
        if rem_total > 0.0 {
            rem_live / rem_total
        } else {
            state.live as f64 / total as f64
        }
    };

    if state.is_inverted {
        1.0 - orig_prob
    } else {
        orig_prob
    }
}

/// 庄家视角第 1 发实弹概率（绝不读取我方私有 known[]）：
/// - 若 dealer_slot0 已通过放大镜确定，返回 1.0 / 0.0；
/// - 剧情模式 (!is_endless) 下，源码 DealerIntelligence.gd 只在剩最后 1 发时确定，
///   其余未知情况不数实空比（由 dealer_ai 按 50/50 抛硬币处理）；
/// - 无尽模式 (is_endless) 下，庄家按公开剩余 live / (live + blank) 推算。
#[inline]
pub fn get_dealer_slot0_live_prob(state: &GameState) -> f64 {
    let total = state.total_shells();
    if total == 0 {
        return 0.0;
    }

    let orig_prob = match state.dealer_slot0 {
        DealerSlot0::Live => 1.0,
        DealerSlot0::Blank => 0.0,
        DealerSlot0::Unknown => {
            if !state.is_endless && total > 1 {
                // 剧情模式下庄家不计算剩余实/空比例（DealerIntelligence.gd CoinFlip）
                0.5
            } else {
                state.live as f64 / total as f64
            }
        }
    };

    if state.is_inverted {
        if !state.is_endless && state.dealer_slot0 == DealerSlot0::Unknown && total > 1 {
            0.5
        } else {
            1.0 - orig_prob
        }
    } else {
        orig_prob
    }
}

/// 后续未知槽位（索引 >= 1，用于一次性手机）为实弹的条件概率
#[inline]
pub fn get_unknown_later_slot_live_prob(state: &GameState) -> f64 {
    let total = state.total_shells();
    if total == 0 {
        return 0.0;
    }
    let (known_live, known_blank) = count_known_shells(state, 0);
    let rem_live = state.live.saturating_sub(known_live) as f64;
    let rem_blank = state.blank.saturating_sub(known_blank) as f64;
    let rem_total = rem_live + rem_blank;
    if rem_total <= 0.0 {
        state.live as f64 / total as f64
    } else {
        rem_live / rem_total
    }
}

/// 返回后续未知槽位索引（最多 7 个，栈数组零分配）
#[inline]
pub fn get_unknown_later_slot_indices(state: &GameState) -> ([usize; MAX_SHELLS], usize) {
    let total = state.total_shells().min(MAX_SHELLS);
    let mut indices = [0usize; MAX_SHELLS];
    let mut len = 0usize;
    let mut i = 1;
    while i < total {
        if state.known[i] == 0 {
            indices[len] = i;
            len += 1;
        }
        i += 1;
    }
    (indices, len)
}

#[inline]
pub fn is_prob_certain_live(p: f64) -> bool {
    p >= 1.0 - EPS
}

#[inline]
pub fn is_prob_certain_blank(p: f64) -> bool {
    p <= EPS
}

#[inline]
pub fn is_prob_stochastic(p: f64) -> bool {
    p > EPS && p < 1.0 - EPS
}

/// 消费第 1 发弹药（开枪或喝啤酒）：
/// - 若 is_inverted 为 true，按翻转前的原始弹种 (!actual_is_live) 扣减 live / blank；
/// - 始终清除 is_inverted 与 dealer_slot0；
/// - reset_saw = true（开枪）或弹匣打空换弹时重置 is_sawed = false；
///   reset_saw = false（喝啤酒且弹匣未空）时保留 is_sawed；
/// - 弹匣打空换弹时，双方手铐状态清零，下一轮固定我方先手。
#[inline]
pub fn pop_slot0(state: &GameState, actual_is_live: bool, reset_saw: bool) -> GameState {
    let mut next = *state;
    let orig_is_live = if state.is_inverted {
        !actual_is_live
    } else {
        actual_is_live
    };

    if orig_is_live {
        next.live = next.live.saturating_sub(1);
    } else {
        next.blank = next.blank.saturating_sub(1);
    }

    let new_total = next.total_shells().min(MAX_SHELLS);
    let mut new_known = [0u8; MAX_SHELLS];
    let mut i = 0;
    while i < new_total {
        if i + 1 < MAX_SHELLS {
            new_known[i] = state.known[i + 1];
        }
        i += 1;
    }
    next.known = new_known;

    next.is_inverted = false;
    next.dealer_slot0 = DealerSlot0::Unknown;

    if reset_saw || new_total == 0 {
        next.is_sawed = false;
    }

    if new_total == 0 {
        next.dealer_cuff = 0;
        next.player_cuff = 0;
        next.turn = TurnOwner::Player;
    }

    next
}

/// 放大镜查看结果结算（适用于我方或庄家）
#[inline]
pub fn resolve_mag_reveal(state: &GameState, viewer: TurnOwner, actual_is_live: bool) -> GameState {
    let mut next = *state;

    if state.is_inverted {
        next.is_inverted = false;
        if actual_is_live {
            next.blank = next.blank.saturating_sub(1);
            next.live = next.live.saturating_add(1);
        } else {
            next.live = next.live.saturating_sub(1);
            next.blank = next.blank.saturating_add(1);
        }
        if next.total_shells() > 0 && next.known[0] != 0 {
            next.known[0] = if actual_is_live { 1 } else { 2 };
        }
    }

    match viewer {
        TurnOwner::Player => {
            if next.total_shells() > 0 {
                next.known[0] = if actual_is_live { 1 } else { 2 };
            }
        }
        TurnOwner::Dealer => {
            next.dealer_slot0 = if actual_is_live {
                DealerSlot0::Live
            } else {
                DealerSlot0::Blank
            };
        }
    }

    next
}

/// 校验状态合法性，合法返回 Ok(())，否则返回中文错误原因
#[allow(dead_code)]
pub fn validate_state(state: &GameState) -> Result<(), String> {
    if state.max_hp < 1 || state.max_hp > 6 {
        return Err("血量上限必须在 1 到 6 之间".into());
    }
    if state.player_hp > state.max_hp {
        return Err("我方血量超出范围".into());
    }
    if state.dealer_hp > state.max_hp {
        return Err("庄家血量超出范围".into());
    }
    let total = state.total_shells();
    if total > MAX_SHELLS {
        return Err("总弹数不能超过 8 发".into());
    }
    let (known_live, known_blank) = count_known_shells(state, 0);
    if known_live > state.live {
        return Err(format!(
            "已知实弹数 ({known_live}) 超过剩余实弹总数 ({})",
            state.live
        ));
    }
    if known_blank > state.blank {
        return Err(format!(
            "已知空弹数 ({known_blank}) 超过剩余空弹总数 ({})",
            state.blank
        ));
    }
    Ok(())
}
