use super::constants::{DEALER_STEAL_PRIORITY, MED_DAMAGE_AMOUNT, MED_HEAL_AMOUNT, MED_HEAL_PROB};
use super::probability::{
    get_dealer_slot0_live_prob, get_true_slot0_live_prob, is_prob_certain_blank,
    is_prob_certain_live, pop_slot0, resolve_mag_reveal, EPS,
};
use super::transition::{apply_inverter_effect, apply_shot};
use super::types::{GameState, ItemKey, TurnOwner};

#[derive(Clone, Copy, Debug)]
pub struct DealerBranch {
    pub prob: f64,
    pub next_state: GameState,
}

/// 零堆分配的庄家分支容器（最多 4 个分支：50/50 开枪 × 实/空）
#[derive(Clone, Debug)]
pub struct DealerStep {
    pub branches: [DealerBranch; 4],
    pub len: usize,
}

impl DealerStep {
    #[inline]
    pub fn slice(&self) -> &[DealerBranch] {
        &self.branches[..self.len]
    }

    #[inline]
    fn from_one(b0: DealerBranch) -> Self {
        Self {
            branches: [b0, b0, b0, b0],
            len: 1,
        }
    }

    #[inline]
    fn from_two(b0: DealerBranch, b1: DealerBranch) -> Self {
        Self {
            branches: [b0, b1, b0, b0],
            len: 2,
        }
    }
}

fn expand_dealer_item(mut base: GameState, item: ItemKey) -> DealerStep {
    match item {
        ItemKey::Cig => {
            if !base.wire_cut_dealer {
                base.dealer_hp = (base.dealer_hp + 1).min(base.max_hp);
            }
            DealerStep::from_one(DealerBranch {
                prob: 1.0,
                next_state: base,
            })
        }
        ItemKey::Saw => {
            base.is_sawed = true;
            DealerStep::from_one(DealerBranch {
                prob: 1.0,
                next_state: base,
            })
        }
        ItemKey::Cuff => {
            base.player_cuff = 1;
            DealerStep::from_one(DealerBranch {
                prob: 1.0,
                next_state: base,
            })
        }
        ItemKey::Inv => DealerStep::from_one(DealerBranch {
            prob: 1.0,
            next_state: apply_inverter_effect(&base, TurnOwner::Dealer),
        }),
        ItemKey::Mag => {
            let p_true = get_true_slot0_live_prob(&base);
            let mut branches = [DealerBranch {
                prob: 0.0,
                next_state: base,
            }; 4];
            let mut len = 0;
            if p_true > EPS {
                branches[len] = DealerBranch {
                    prob: p_true,
                    next_state: resolve_mag_reveal(&base, TurnOwner::Dealer, true),
                };
                len += 1;
            }
            if 1.0 - p_true > EPS {
                branches[len] = DealerBranch {
                    prob: 1.0 - p_true,
                    next_state: resolve_mag_reveal(&base, TurnOwner::Dealer, false),
                };
                len += 1;
            }
            DealerStep { branches, len }
        }
        ItemKey::Med => {
            let mut hurt = base;
            hurt.dealer_hp = hurt.dealer_hp.saturating_sub(MED_DAMAGE_AMOUNT);
            if !base.wire_cut_dealer {
                base.dealer_hp = (base.dealer_hp + MED_HEAL_AMOUNT).min(base.max_hp);
            }
            DealerStep::from_two(
                DealerBranch {
                    prob: MED_HEAL_PROB,
                    next_state: base,
                },
                DealerBranch {
                    prob: 1.0 - MED_HEAL_PROB,
                    next_state: hurt,
                },
            )
        }
        ItemKey::Beer => {
            let p_true = get_true_slot0_live_prob(&base);
            let mut branches = [DealerBranch {
                prob: 0.0,
                next_state: base,
            }; 4];
            let mut len = 0;
            if p_true > EPS {
                branches[len] = DealerBranch {
                    prob: p_true,
                    next_state: pop_slot0(&base, true, false),
                };
                len += 1;
            }
            if 1.0 - p_true > EPS {
                branches[len] = DealerBranch {
                    prob: 1.0 - p_true,
                    next_state: pop_slot0(&base, false, false),
                };
                len += 1;
            }
            DealerStep { branches, len }
        }
        ItemKey::Phone | ItemKey::Adrenaline => DealerStep::from_one(DealerBranch {
            prob: 1.0,
            next_state: base,
        }),
    }
}

fn push_dealer_shot(
    state: &GameState,
    target: TurnOwner,
    weight: f64,
    branches: &mut [DealerBranch; 4],
    len: &mut usize,
) {
    let p_true = get_true_slot0_live_prob(state);
    if p_true > EPS {
        branches[*len] = DealerBranch {
            prob: weight * p_true,
            next_state: apply_shot(state, TurnOwner::Dealer, target, true),
        };
        *len += 1;
    }
    if 1.0 - p_true > EPS {
        branches[*len] = DealerBranch {
            prob: weight * (1.0 - p_true),
            next_state: apply_shot(state, TurnOwner::Dealer, target, false),
        };
        *len += 1;
    }
}

/// 庄家 AI 固定策略树（对齐真实 Steam DealerIntelligence.gd，并区分剧情模式与无尽模式）
pub fn get_dealer_step(state: &GameState) -> DealerStep {
    let total = state.total_shells();
    let di = &state.dealer_items;
    let pi = &state.player_items;

    let p_dealer = get_dealer_slot0_live_prob(state);
    let dealer_knows_live = is_prob_certain_live(p_dealer);
    let dealer_knows_blank = is_prob_certain_blank(p_dealer);
    let dealer_uncertain = !dealer_knows_live && !dealer_knows_blank;

    // 1. 香烟（注意：即使剪线，真游戏 DealerIntelligence.gd 也会在血 < maxHp 时抽烟，只是不回血）
    if state.dealer_hp < state.max_hp && di.get(ItemKey::Cig) > 0 {
        let mut base = *state;
        base.dealer_items.dec(ItemKey::Cig);
        return expand_dealer_item(base, ItemKey::Cig);
    }

    // 2. 放大镜
    if dealer_uncertain && total > 1 && di.get(ItemKey::Mag) > 0 {
        let mut base = *state;
        base.dealer_items.dec(ItemKey::Mag);
        return expand_dealer_item(base, ItemKey::Mag);
    }

    // 3. 肾上腺素（偷取我方道具并立即生效）
    if di.get(ItemKey::Adrenaline) > 0 {
        for steal in DEALER_STEAL_PRIORITY {
            if pi.get(steal) == 0 {
                continue;
            }
            let useful = match steal {
                ItemKey::Saw => !state.is_sawed && (dealer_knows_live || p_dealer > 0.5 + EPS),
                ItemKey::Cig => state.dealer_hp < state.max_hp,
                ItemKey::Mag => dealer_uncertain && total > 1,
                ItemKey::Cuff => state.player_cuff == 0 && total > 1 && !dealer_knows_blank,
                ItemKey::Inv => dealer_knows_blank,
                ItemKey::Med => {
                    state.dealer_hp < state.max_hp
                        && di.get(ItemKey::Cig) == 0
                        && state.dealer_hp >= 2
                }
                ItemKey::Beer => {
                    total > 1
                        && ((dealer_knows_blank && di.get(ItemKey::Inv) == 0)
                            || (dealer_uncertain && p_dealer < 0.4 - EPS))
                }
                _ => false,
            };
            if useful {
                let mut base = *state;
                base.dealer_items.dec(ItemKey::Adrenaline);
                base.player_items.dec(steal);
                return expand_dealer_item(base, steal);
            }
        }
    }

    // 4. 过期药
    if state.dealer_hp < state.max_hp
        && di.get(ItemKey::Cig) == 0
        && state.dealer_hp >= 2
        && di.get(ItemKey::Med) > 0
    {
        let mut base = *state;
        base.dealer_items.dec(ItemKey::Med);
        return expand_dealer_item(base, ItemKey::Med);
    }

    // 5. 手铐
    if state.player_cuff == 0 && total > 1 && !dealer_knows_blank && di.get(ItemKey::Cuff) > 0 {
        let mut base = *state;
        base.dealer_items.dec(ItemKey::Cuff);
        return expand_dealer_item(base, ItemKey::Cuff);
    }

    // 6. 手锯（已知实弹或无尽模式实弹占优时直接锯）
    if !state.is_sawed && (dealer_knows_live || p_dealer > 0.5 + EPS) && di.get(ItemKey::Saw) > 0 {
        let mut base = *state;
        base.dealer_items.dec(ItemKey::Saw);
        return expand_dealer_item(base, ItemKey::Saw);
    }

    // 7. 逆转器
    if dealer_knows_blank && di.get(ItemKey::Inv) > 0 {
        let mut base = *state;
        base.dealer_items.dec(ItemKey::Inv);
        return expand_dealer_item(base, ItemKey::Inv);
    }

    // 8. 啤酒
    if total > 1
        && di.get(ItemKey::Beer) > 0
        && ((dealer_knows_blank && di.get(ItemKey::Inv) == 0)
            || (dealer_uncertain && p_dealer < 0.4 - EPS))
    {
        let mut base = *state;
        base.dealer_items.dec(ItemKey::Beer);
        return expand_dealer_item(base, ItemKey::Beer);
    }

    // 9. 开枪（对齐 DealerIntelligence.gd:206：未知均势/剧情盲打且有手锯时，50% 锯管打玩家 + 50% 不锯打自己）
    let mut branches = [DealerBranch {
        prob: 0.0,
        next_state: *state,
    }; 4];
    let mut len = 0;

    if dealer_knows_live || p_dealer > 0.5 + EPS {
        push_dealer_shot(state, TurnOwner::Player, 1.0, &mut branches, &mut len);
    } else if dealer_knows_blank || p_dealer < 0.5 - EPS {
        push_dealer_shot(state, TurnOwner::Dealer, 1.0, &mut branches, &mut len);
    } else if !state.is_sawed && di.get(ItemKey::Saw) > 0 {
        // 50% 决定打玩家并先锯管，50% 决定不锯打自己
        let mut sawed = *state;
        sawed.dealer_items.dec(ItemKey::Saw);
        sawed.is_sawed = true;
        push_dealer_shot(&sawed, TurnOwner::Player, 0.5, &mut branches, &mut len);
        push_dealer_shot(state, TurnOwner::Dealer, 0.5, &mut branches, &mut len);
    } else {
        push_dealer_shot(state, TurnOwner::Player, 0.5, &mut branches, &mut len);
        push_dealer_shot(state, TurnOwner::Dealer, 0.5, &mut branches, &mut len);
    }

    DealerStep { branches, len }
}
