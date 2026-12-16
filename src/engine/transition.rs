use super::constants::{MED_DAMAGE_AMOUNT, MED_HEAL_AMOUNT, MED_HEAL_PROB};
use super::probability::{
    get_true_slot0_live_prob, get_unknown_later_slot_indices, get_unknown_later_slot_live_prob,
    is_prob_stochastic, pop_slot0, resolve_mag_reveal, EPS,
};
use super::types::{
    Action, ActionKind, ActionOutcome, DealerSlot0, GameState, ItemKey, ShootTarget, TurnOwner,
    MAX_SHELLS,
};

#[derive(Clone, Debug)]
pub struct ActionBranch {
    pub name: String,
    pub prob: f64,
    pub next_state: GameState,
    pub outcome: Option<ActionOutcome>,
}

/// 开枪后的回合与手铐状态结算
#[inline]
pub fn resolve_turn_after_shot(
    mut next: GameState,
    shooter: TurnOwner,
    hit_self_blank: bool,
) -> GameState {
    if next.player_hp == 0 || next.dealer_hp == 0 || next.total_shells() == 0 {
        return next;
    }
    if hit_self_blank {
        next.turn = shooter;
        return next;
    }

    match shooter {
        TurnOwner::Player => {
            if next.player_cuff == 2 {
                next.player_cuff = 0;
            }
            if next.dealer_cuff == 1 {
                next.dealer_cuff = 2;
                next.turn = TurnOwner::Player;
            } else {
                next.turn = TurnOwner::Dealer;
            }
        }
        TurnOwner::Dealer => {
            if next.dealer_cuff == 2 {
                next.dealer_cuff = 0;
            }
            if next.player_cuff == 1 {
                next.player_cuff = 2;
                next.turn = TurnOwner::Dealer;
            } else {
                next.turn = TurnOwner::Player;
            }
        }
    }

    next
}

/// 执行一次开枪（开枪后无论实弹空弹，is_sawed 必定重置为 false）
#[inline]
pub fn apply_shot(
    state: &GameState,
    shooter: TurnOwner,
    victim: TurnOwner,
    actual_is_live: bool,
) -> GameState {
    let dmg = if state.is_sawed { 2 } else { 1 };
    let mut next = pop_slot0(state, actual_is_live, true);

    if actual_is_live {
        match victim {
            TurnOwner::Dealer => next.dealer_hp = next.dealer_hp.saturating_sub(dmg),
            TurnOwner::Player => next.player_hp = next.player_hp.saturating_sub(dmg),
        }
    }

    let hit_self_blank = !actual_is_live && shooter == victim;
    resolve_turn_after_shot(next, shooter, hit_self_blank)
}

/// 执行逆转器对弹匣和极性的修改（不扣减道具数量）
#[inline]
pub fn apply_inverter_effect(state: &GameState, actor: TurnOwner) -> GameState {
    let mut next = *state;

    if actor == TurnOwner::Dealer {
        if next.is_inverted {
            next.is_inverted = false;
            next.dealer_slot0 = DealerSlot0::Live;
        } else {
            next.blank = next.blank.saturating_sub(1);
            next.live = next.live.saturating_add(1);
            next.dealer_slot0 = DealerSlot0::Live;
            if next.total_shells() > 0 && next.known[0] == 2 {
                next.known[0] = 1;
            }
        }
        return next;
    }

    if next.total_shells() > 0 && next.known[0] != 0 {
        if next.is_inverted {
            next.is_inverted = false;
        } else if next.known[0] == 1 {
            next.known[0] = 2;
            next.live = next.live.saturating_sub(1);
            next.blank = next.blank.saturating_add(1);
            if next.dealer_slot0 == DealerSlot0::Live {
                next.dealer_slot0 = DealerSlot0::Blank;
            }
        } else {
            next.known[0] = 1;
            next.blank = next.blank.saturating_sub(1);
            next.live = next.live.saturating_add(1);
            if next.dealer_slot0 == DealerSlot0::Blank {
                next.dealer_slot0 = DealerSlot0::Live;
            }
        }
        return next;
    }

    if next.dealer_slot0 != DealerSlot0::Unknown {
        if next.is_inverted {
            next.is_inverted = false;
        } else if next.dealer_slot0 == DealerSlot0::Live {
            next.dealer_slot0 = DealerSlot0::Blank;
            next.live = next.live.saturating_sub(1);
            next.blank = next.blank.saturating_add(1);
        } else {
            next.dealer_slot0 = DealerSlot0::Live;
            next.blank = next.blank.saturating_sub(1);
            next.live = next.live.saturating_add(1);
        }
        return next;
    }

    next.is_inverted = !next.is_inverted;
    next
}

/// 生成我方当前回合的所有合法动作（含满血偷香烟拆回血与防偷保留，过滤剪断电线后的无效回血）
pub fn get_legal_player_actions(state: &GameState) -> Vec<Action> {
    let total = state.total_shells();
    if state.turn != TurnOwner::Player
        || state.player_hp == 0
        || state.dealer_hp == 0
        || total == 0
    {
        return Vec::new();
    }

    let mut actions = Vec::with_capacity(16);
    let pi = &state.player_items;
    let di = &state.dealer_items;
    let p_true = get_true_slot0_live_prob(state);
    let slot0_stochastic = is_prob_stochastic(p_true);
    let dealer_has_adrenaline = di.get(ItemKey::Adrenaline) > 0;
    let player_can_heal = !state.wire_cut_player && state.player_hp < state.max_hp;
    let dealer_can_steal_heal = dealer_has_adrenaline && !state.wire_cut_dealer;

    let need_phone_check = total >= 2
        && (pi.get(ItemKey::Phone) > 0
            || (pi.get(ItemKey::Adrenaline) > 0 && di.get(ItemKey::Phone) > 0));
    let (_, unknown_later_len) = if need_phone_check {
        get_unknown_later_slot_indices(state)
    } else {
        ([0; MAX_SHELLS], 0)
    };
    let p_later_live = if unknown_later_len > 0 {
        get_unknown_later_slot_live_prob(state)
    } else {
        0.0
    };
    let phone_stochastic =
        unknown_later_len > 0 && (unknown_later_len > 1 || is_prob_stochastic(p_later_live));

    if pi.get(ItemKey::Mag) > 0
        && state.known[0] == 0
        && (slot0_stochastic || (dealer_has_adrenaline && state.live > 0 && state.blank > 0))
    {
        actions.push(Action {
            kind: ActionKind::Item { item: ItemKey::Mag },
            label: "使用放大镜".into(),
            stochastic: slot0_stochastic,
        });
    }

    // 肾上腺素偷放大镜属于最高优先级信息动作，排在手锯/逆转器之前以便尽早建立高 alpha 与正确连招顺序
    if pi.get(ItemKey::Adrenaline) > 0 && di.get(ItemKey::Mag) > 0 && state.known[0] == 0 && slot0_stochastic {
        actions.push(Action {
            kind: ActionKind::Adrenaline {
                steal: ItemKey::Mag,
            },
            label: "肾上腺素偷放大镜".into(),
            stochastic: true,
        });
    }

    if pi.get(ItemKey::Cuff) > 0 && state.dealer_cuff == 0 {
        actions.push(Action {
            kind: ActionKind::Item {
                item: ItemKey::Cuff,
            },
            label: "手铐锁庄家".into(),
            stochastic: false,
        });
    }

    if pi.get(ItemKey::Saw) > 0
        && !state.is_sawed
        && (p_true > EPS
            || pi.get(ItemKey::Inv) > 0
            || pi.get(ItemKey::Beer) > 0
            || dealer_has_adrenaline
            || (pi.get(ItemKey::Adrenaline) > 0
                && (di.get(ItemKey::Inv) > 0 || di.get(ItemKey::Beer) > 0)))
    {
        actions.push(Action {
            kind: ActionKind::Item { item: ItemKey::Saw },
            label: "使用手锯".into(),
            stochastic: false,
        });
    }

    if pi.get(ItemKey::Inv) > 0 && !state.is_inverted {
        actions.push(Action {
            kind: ActionKind::Item { item: ItemKey::Inv },
            label: "使用逆转器".into(),
            stochastic: false,
        });
    }

    // 自有香烟：掉血且未剪电线时可用；满血仅在庄家有肾上腺素且庄家未剪电线时允许防偷消耗
    if pi.get(ItemKey::Cig) > 0 && (player_can_heal || dealer_can_steal_heal) {
        actions.push(Action {
            kind: ActionKind::Item { item: ItemKey::Cig },
            label: if player_can_heal {
                "抽香烟 (+1血)".into()
            } else {
                "抽香烟 (防庄家偷)".into()
            },
            stochastic: false,
        });
    }

    if pi.get(ItemKey::Adrenaline) > 0 {
        for steal in ItemKey::STEALABLE {
            if di.get(steal) == 0 {
                continue;
            }
            if steal == ItemKey::Mag && state.known[0] == 0 && slot0_stochastic {
                continue; // 已前置排在顶部
            }
            if steal == ItemKey::Saw && state.is_sawed {
                continue;
            }
            if steal == ItemKey::Cuff && state.dealer_cuff != 0 {
                continue;
            }
            if steal == ItemKey::Inv && state.is_inverted {
                continue;
            }
            // 双方都剪断电线时，偷香烟或过期药无任何回血/拆回血价值
            if steal == ItemKey::Cig && state.wire_cut_player && state.wire_cut_dealer {
                continue;
            }
            if steal == ItemKey::Med && state.wire_cut_player && state.wire_cut_dealer {
                continue;
            }

            let stochastic = match steal {
                ItemKey::Mag => state.known[0] == 0 && slot0_stochastic,
                ItemKey::Beer => slot0_stochastic,
                ItemKey::Med => true,
                ItemKey::Phone => phone_stochastic,
                _ => false,
            };

            actions.push(Action {
                kind: ActionKind::Adrenaline { steal },
                label: format!("肾上腺素偷{}", steal.name()),
                stochastic,
            });
        }
    }

    if pi.get(ItemKey::Beer) > 0 {
        actions.push(Action {
            kind: ActionKind::Item {
                item: ItemKey::Beer,
            },
            label: "喝啤酒退弹".into(),
            stochastic: slot0_stochastic,
        });
    }

    if pi.get(ItemKey::Phone) > 0 && unknown_later_len > 0 {
        actions.push(Action {
            kind: ActionKind::Item {
                item: ItemKey::Phone,
            },
            label: "使用一次性手机".into(),
            stochastic: phone_stochastic,
        });
    }

    // 自有过期药：未剪电线且掉血时可用（1血且满血不乱吃；剪电线后吃药只有 50% 扣血无回血，禁止）
    if pi.get(ItemKey::Med) > 0 && player_can_heal {
        actions.push(Action {
            kind: ActionKind::Item { item: ItemKey::Med },
            label: "吃过期药".into(),
            stochastic: true,
        });
    }

    actions.push(Action {
        kind: ActionKind::Shoot {
            target: ShootTarget::Dealer,
        },
        label: "朝庄家开枪".into(),
        stochastic: slot0_stochastic,
    });

    actions.push(Action {
        kind: ActionKind::Shoot {
            target: ShootTarget::SelfTarget,
        },
        label: "朝自己开枪".into(),
        stochastic: slot0_stochastic,
    });

    actions
}

/// 生成处于“已注射肾上腺素、正在选择偷取庄家哪个道具并立即生效”阶段的候选动作
pub fn get_steal_choice_actions(state: &GameState, avail_dealer: &[String]) -> Vec<Action> {
    let total = state.total_shells();
    if state.player_hp == 0 || state.dealer_hp == 0 || total == 0 {
        return Vec::new();
    }

    let p_true = get_true_slot0_live_prob(state);
    let slot0_stochastic = is_prob_stochastic(p_true);
    let (_, unknown_later_len) = get_unknown_later_slot_indices(state);
    let p_later_live = if unknown_later_len > 0 {
        get_unknown_later_slot_live_prob(state)
    } else {
        0.0
    };
    let phone_stochastic =
        unknown_later_len > 0 && (unknown_later_len > 1 || is_prob_stochastic(p_later_live));

    let mut actions = Vec::new();
    for steal in ItemKey::STEALABLE {
        if state.dealer_items.get(steal) == 0 {
            continue;
        }
        if steal == ItemKey::Saw && state.is_sawed {
            continue;
        }
        if steal == ItemKey::Cuff && state.dealer_cuff != 0 {
            continue;
        }
        if !avail_dealer.is_empty()
            && !avail_dealer
                .iter()
                .any(|x| x.eq_ignore_ascii_case(steal.godot_name()))
        {
            continue;
        }

        let stochastic = match steal {
            ItemKey::Mag => state.known[0] == 0 && slot0_stochastic,
            ItemKey::Beer => slot0_stochastic,
            ItemKey::Med => true,
            ItemKey::Phone => phone_stochastic,
            _ => false,
        };

        actions.push(Action {
            kind: ActionKind::Adrenaline { steal },
            label: format!("偷取并立即使用 {}", steal.name()),
            stochastic,
        });
    }
    actions
}

/// 展开玩家使用（或肾上腺素偷取并立即使用）道具的效果
pub fn expand_player_item_effect(mut base: GameState, item: ItemKey) -> Vec<ActionBranch> {
    match item {
        ItemKey::Cig => {
            if !base.wire_cut_player {
                base.player_hp = (base.player_hp + 1).min(base.max_hp);
            }
            vec![ActionBranch {
                name: if base.wire_cut_player {
                    "已剪电线，不回血".into()
                } else {
                    "回复 1 血".into()
                },
                prob: 1.0,
                next_state: base,
                outcome: None,
            }]
        }
        ItemKey::Saw => {
            base.is_sawed = true;
            vec![ActionBranch {
                name: "锯断枪管".into(),
                prob: 1.0,
                next_state: base,
                outcome: None,
            }]
        }
        ItemKey::Cuff => {
            base.dealer_cuff = 1;
            vec![ActionBranch {
                name: "铐住庄家".into(),
                prob: 1.0,
                next_state: base,
                outcome: None,
            }]
        }
        ItemKey::Inv => {
            let next = apply_inverter_effect(&base, TurnOwner::Player);
            vec![ActionBranch {
                name: "逆转当前弹".into(),
                prob: 1.0,
                next_state: next,
                outcome: None,
            }]
        }
        ItemKey::Mag => {
            if base.known[0] != 0 {
                let actual_is_live = if base.known[0] == 1 {
                    !base.is_inverted
                } else {
                    base.is_inverted
                };
                let next = resolve_mag_reveal(&base, TurnOwner::Player, actual_is_live);
                return vec![ActionBranch {
                    name: if actual_is_live {
                        "看到实弹".into()
                    } else {
                        "看到空弹".into()
                    },
                    prob: 1.0,
                    next_state: next,
                    outcome: Some(ActionOutcome::Shell {
                        is_live: actual_is_live,
                    }),
                }];
            }
            let p_live = get_true_slot0_live_prob(&base);
            let mut branches = Vec::with_capacity(2);
            if p_live > EPS {
                branches.push(ActionBranch {
                    name: "看到实弹".into(),
                    prob: p_live,
                    next_state: resolve_mag_reveal(&base, TurnOwner::Player, true),
                    outcome: Some(ActionOutcome::Shell { is_live: true }),
                });
            }
            if 1.0 - p_live > EPS {
                branches.push(ActionBranch {
                    name: "看到空弹".into(),
                    prob: 1.0 - p_live,
                    next_state: resolve_mag_reveal(&base, TurnOwner::Player, false),
                    outcome: Some(ActionOutcome::Shell { is_live: false }),
                });
            }
            branches
        }
        ItemKey::Beer => {
            let p_live = get_true_slot0_live_prob(&base);
            let mut branches = Vec::with_capacity(2);
            if p_live > EPS {
                branches.push(ActionBranch {
                    name: "退出实弹".into(),
                    prob: p_live,
                    next_state: pop_slot0(&base, true, false),
                    outcome: Some(ActionOutcome::Shell { is_live: true }),
                });
            }
            if 1.0 - p_live > EPS {
                branches.push(ActionBranch {
                    name: "退出空弹".into(),
                    prob: 1.0 - p_live,
                    next_state: pop_slot0(&base, false, false),
                    outcome: Some(ActionOutcome::Shell { is_live: false }),
                });
            }
            branches
        }
        ItemKey::Med => {
            let mut hurt = base;
            hurt.player_hp = hurt.player_hp.saturating_sub(MED_DAMAGE_AMOUNT);

            if !base.wire_cut_player {
                base.player_hp = (base.player_hp + MED_HEAL_AMOUNT).min(base.max_hp);
            }

            vec![
                ActionBranch {
                    name: if base.wire_cut_player {
                        "生效 (已剪线不回血)".into()
                    } else {
                        format!("生效 (+{MED_HEAL_AMOUNT}血)")
                    },
                    prob: MED_HEAL_PROB,
                    next_state: base,
                    outcome: Some(ActionOutcome::Med { healed: true }),
                },
                ActionBranch {
                    name: format!("失效 (-{MED_DAMAGE_AMOUNT}血)"),
                    prob: 1.0 - MED_HEAL_PROB,
                    next_state: hurt,
                    outcome: Some(ActionOutcome::Med { healed: false }),
                },
            ]
        }
        ItemKey::Phone => {
            let (indices, len) = get_unknown_later_slot_indices(&base);
            if len == 0 {
                return vec![ActionBranch {
                    name: "无新弹位信息".into(),
                    prob: 1.0,
                    next_state: base,
                    outcome: None,
                }];
            }

            let slot_weight = 1.0 / (len as f64);
            let p_later_live = get_unknown_later_slot_live_prob(&base);
            let mut branches = Vec::with_capacity(len * 2);

            for &idx in &indices[..len] {
                if p_later_live > EPS {
                    let mut next = base;
                    next.known[idx] = 1;
                    branches.push(ActionBranch {
                        name: format!("第 {} 发实弹", idx + 1),
                        prob: slot_weight * p_later_live,
                        next_state: next,
                        outcome: Some(ActionOutcome::Phone {
                            slot_index: idx,
                            is_live: true,
                        }),
                    });
                }
                if 1.0 - p_later_live > EPS {
                    let mut next = base;
                    next.known[idx] = 2;
                    branches.push(ActionBranch {
                        name: format!("第 {} 发空弹", idx + 1),
                        prob: slot_weight * (1.0 - p_later_live),
                        next_state: next,
                        outcome: Some(ActionOutcome::Phone {
                            slot_index: idx,
                            is_live: false,
                        }),
                    });
                }
            }
            branches
        }
        ItemKey::Adrenaline => Vec::new(),
    }
}

/// 展开我方一个合法动作的所有可能后继状态与概率权重
pub fn get_action_transitions(state: &GameState, action: &Action) -> Vec<ActionBranch> {
    match action.kind {
        ActionKind::Shoot { target } => {
            let p_live = get_true_slot0_live_prob(state);
            let victim = match target {
                ShootTarget::Dealer => TurnOwner::Dealer,
                ShootTarget::SelfTarget => TurnOwner::Player,
            };
            let mut branches = Vec::with_capacity(2);
            if p_live > EPS {
                branches.push(ActionBranch {
                    name: if target == ShootTarget::Dealer {
                        "实弹击中庄家".into()
                    } else {
                        "实弹击中自己".into()
                    },
                    prob: p_live,
                    next_state: apply_shot(state, TurnOwner::Player, victim, true),
                    outcome: Some(ActionOutcome::Shell { is_live: true }),
                });
            }
            if 1.0 - p_live > EPS {
                branches.push(ActionBranch {
                    name: if target == ShootTarget::Dealer {
                        "空弹未命中".into()
                    } else {
                        "空弹保留回合".into()
                    },
                    prob: 1.0 - p_live,
                    next_state: apply_shot(state, TurnOwner::Player, victim, false),
                    outcome: Some(ActionOutcome::Shell { is_live: false }),
                });
            }
            branches
        }
        ActionKind::Item { item } => {
            let mut base = *state;
            base.player_items.dec(item);
            expand_player_item_effect(base, item)
        }
        ActionKind::Adrenaline { steal } => {
            let mut base = *state;
            base.player_items.dec(ItemKey::Adrenaline);
            base.dealer_items.dec(steal);
            expand_player_item_effect(base, steal)
        }
    }
}

/// 展开“已用肾上腺素，直接偷取并立即生效”的后继分支（不再扣减我方肾上腺素）
pub fn get_steal_only_transitions(state: &GameState, steal: ItemKey) -> Vec<ActionBranch> {
    let mut base = *state;
    base.dealer_items.dec(steal);
    expand_player_item_effect(base, steal)
}

/// 确定性状态转移入口（单测用）
#[allow(dead_code)]
pub fn apply_action(
    state: &GameState,
    action: &Action,
    outcome: Option<ActionOutcome>,
) -> Result<GameState, String> {
    match action.kind {
        ActionKind::Shoot { target } => {
            let victim = match target {
                ShootTarget::Dealer => TurnOwner::Dealer,
                ShootTarget::SelfTarget => TurnOwner::Player,
            };
            if let Some(ActionOutcome::Shell { is_live }) = outcome {
                return Ok(apply_shot(state, TurnOwner::Player, victim, is_live));
            }
            let branches = get_action_transitions(state, action);
            if branches.len() == 1 {
                return Ok(branches[0].next_state);
            }
            Err("随机开枪动作必须提供 shell outcome".into())
        }
        ActionKind::Item { item } | ActionKind::Adrenaline { steal: item } => {
            let mut base = *state;
            match action.kind {
                ActionKind::Item { item } => base.player_items.dec(item),
                ActionKind::Adrenaline { steal } => {
                    base.player_items.dec(ItemKey::Adrenaline);
                    base.dealer_items.dec(steal);
                }
                ActionKind::Shoot { .. } => unreachable!(),
            }

            if item == ItemKey::Mag {
                if let Some(ActionOutcome::Shell { is_live }) = outcome {
                    return Ok(resolve_mag_reveal(&base, TurnOwner::Player, is_live));
                }
            }
            if item == ItemKey::Beer {
                if let Some(ActionOutcome::Shell { is_live }) = outcome {
                    return Ok(pop_slot0(&base, is_live, false));
                }
            }
            if item == ItemKey::Med {
                if let Some(ActionOutcome::Med { healed }) = outcome {
                    if healed {
                        if !base.wire_cut_player {
                            base.player_hp = (base.player_hp + MED_HEAL_AMOUNT).min(base.max_hp);
                        }
                    } else {
                        base.player_hp = base.player_hp.saturating_sub(MED_DAMAGE_AMOUNT);
                    }
                    return Ok(base);
                }
            }
            if item == ItemKey::Phone {
                if let Some(ActionOutcome::Phone {
                    slot_index,
                    is_live,
                }) = outcome
                {
                    if slot_index < base.total_shells() {
                        base.known[slot_index] = if is_live { 1 } else { 2 };
                    }
                    return Ok(base);
                }
            }

            let branches = expand_player_item_effect(base, item);
            if branches.len() == 1 {
                return Ok(branches[0].next_state);
            }
            Err(format!("随机动作 \"{}\" 必须提供对应的 outcome", action.label))
        }
    }
}
