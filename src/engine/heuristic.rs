use super::constants::HEURISTIC_WEIGHTS;
use super::probability::get_true_slot0_live_prob;
use super::types::{DealerSlot0, GameState, ItemCounts, ItemKey, TurnOwner, MAX_SHELLS};

#[inline]
fn evaluate_side_items(items: &ItemCounts, hp: u8, max_hp: u8, wire_cut: bool) -> f64 {
    let mut total = 0.0;
    for key in ItemKey::ALL {
        let count = items.get(key);
        if count == 0 {
            continue;
        }
        let mut unit_val = key.heuristic_value();
        if key == ItemKey::Cig {
            if wire_cut {
                unit_val = 0.0;
            } else if hp >= max_hp {
                unit_val *= HEURISTIC_WEIGHTS.full_hp_cig_factor;
            }
        } else if key == ItemKey::Med {
            if wire_cut {
                unit_val = 0.0;
            } else if hp <= 1 {
                unit_val *= HEURISTIC_WEIGHTS.one_hp_med_factor;
            } else if hp >= max_hp {
                unit_val *= HEURISTIC_WEIGHTS.full_hp_med_factor;
            }
        }
        total += (count as f64) * unit_val;
    }
    total
}

/// 跨轮次残局估值函数（双向严格对称；换弹不继承手铐/手锯/情报；支持剧情第 3 局剪电线）
#[inline]
pub fn evaluate_heuristic(state: &GameState) -> f64 {
    if state.dealer_hp == 0 {
        return 1.0;
    }
    if state.player_hp == 0 {
        return 0.0;
    }

    let max_hp = state.max_hp.max(1);
    let hp_diff = (state.player_hp as f64 - state.dealer_hp as f64) / (max_hp as f64);
    let mut score = hp_diff * HEURISTIC_WEIGHTS.hp_diff_weight;

    // 1 血额外修正：严格双向对称
    if state.player_hp == 1 {
        score -= HEURISTIC_WEIGHTS.one_hp_penalty;
    }
    if state.dealer_hp == 1 {
        score += HEURISTIC_WEIGHTS.one_hp_penalty;
    }

    let total = state.total_shells().min(MAX_SHELLS);
    if total == 0 {
        score += HEURISTIC_WEIGHTS.reload_first_mover_base / (max_hp as f64).sqrt();
    } else {
        score += match state.turn {
            TurnOwner::Player => HEURISTIC_WEIGHTS.mid_round_turn_bonus,
            TurnOwner::Dealer => -HEURISTIC_WEIGHTS.mid_round_turn_bonus,
        };

        if state.dealer_cuff == 1 {
            score += ItemKey::Cuff.heuristic_value() * 0.95;
        }
        if state.player_cuff == 1 {
            score -= ItemKey::Cuff.heuristic_value() * 0.95;
        }

        if state.is_sawed {
            let p_live = get_true_slot0_live_prob(state);
            // 空弹锯管毫无价值，仅按真实实弹概率计分；且已盲逆转时不给额外锯管虚分
            let saw_bonus = if state.is_inverted {
                ItemKey::Saw.heuristic_value() * 0.45 * p_live
            } else {
                ItemKey::Saw.heuristic_value() * 0.85 * p_live
            };
            score += match state.turn {
                TurnOwner::Player => saw_bonus,
                TurnOwner::Dealer => -saw_bonus,
            };
        }

        if state.live > 0 && state.blank > 0 {
            if state.known[0] != 0 {
                score += ItemKey::Mag.heuristic_value() * 0.55;
            }
            for i in 1..total {
                if state.known[i] != 0 {
                    score += ItemKey::Phone.heuristic_value() * 0.65;
                }
            }
            if state.dealer_slot0 != DealerSlot0::Unknown {
                score -= ItemKey::Mag.heuristic_value() * 0.55;
            }
        }
    }

    let player_item_val = evaluate_side_items(
        &state.player_items,
        state.player_hp,
        max_hp,
        state.wire_cut_player,
    );
    let dealer_item_val = evaluate_side_items(
        &state.dealer_items,
        state.dealer_hp,
        max_hp,
        state.wire_cut_dealer,
    );
    score += player_item_val - dealer_item_val;

    1.0 / (1.0 + (-HEURISTIC_WEIGHTS.sigmoid_k * score).exp())
}
