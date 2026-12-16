use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use rustc_hash::FxHashMap;

use super::constants::DEFAULT_NODE_BUDGET;
use super::dealer_ai::get_dealer_step;
use super::heuristic::evaluate_heuristic;
use super::probability::{get_true_slot0_live_prob, is_prob_stochastic, pop_slot0, resolve_mag_reveal, EPS};
use super::transition::{
    apply_inverter_effect, apply_shot, get_action_transitions, get_legal_player_actions,
    get_steal_choice_actions, get_steal_only_transitions, ActionBranch,
};
use super::types::{
    Action, ActionKind, DealerSlot0, GameState, ItemCounts, ItemKey, OutcomeBranch, RankedAction,
    ShootTarget, SolveResult, TerminalKind, TurnOwner, MAX_SHELLS,
};

const DEPTH_SCHEDULE: [u8; 10] = [1, 2, 3, 4, 5, 6, 8, 12, 24, 64];
const TIE_EPS: f64 = 1e-5;

/// 零堆分配位打包状态 Key（覆盖所有状态维度，包括剧情/无尽与电线剪断状态，无碰撞）
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct StateKey {
    pub meta_and_known: u64,
    pub player_items: u64,
    pub dealer_items: u64,
}

#[inline]
fn pack_items(items: &ItemCounts) -> u64 {
    let a = &items.0;
    (a[0] as u64)
        | ((a[1] as u64) << 4)
        | ((a[2] as u64) << 8)
        | ((a[3] as u64) << 12)
        | ((a[4] as u64) << 16)
        | ((a[5] as u64) << 20)
        | ((a[6] as u64) << 24)
        | ((a[7] as u64) << 28)
        | ((a[8] as u64) << 32)
}

#[inline]
pub fn serialize_state(s: &GameState) -> StateKey {
    let d0 = match s.dealer_slot0 {
        DealerSlot0::Unknown => 0u64,
        DealerSlot0::Live => 1u64,
        DealerSlot0::Blank => 2u64,
    };

    let meta: u64 = (if s.turn == TurnOwner::Player { 0 } else { 1 })
        | ((s.max_hp as u64) << 1)
        | ((s.player_hp as u64) << 4)
        | ((s.dealer_hp as u64) << 7)
        | ((s.live as u64) << 10)
        | ((s.blank as u64) << 14)
        | (d0 << 18)
        | ((s.is_inverted as u64) << 20)
        | ((s.is_sawed as u64) << 21)
        | ((s.dealer_cuff as u64) << 22)
        | ((s.player_cuff as u64) << 24)
        | ((s.is_endless as u64) << 26)
        | ((s.wire_cut_player as u64) << 27)
        | ((s.wire_cut_dealer as u64) << 28);

    let total = s.total_shells().min(MAX_SHELLS);
    let mut known_bits = 0u64;
    let mut i = 0;
    while i < total {
        known_bits = (known_bits << 2) | (s.known[i] as u64);
        i += 1;
    }

    StateKey {
        meta_and_known: meta | (known_bits << 32),
        player_items: pack_items(&s.player_items),
        dealer_items: pack_items(&s.dealer_items),
    }
}

pub type ExactMemo = FxHashMap<StateKey, f64>;

/// 同回合内完全可交换的确定性道具规范顺序编号：
/// {香烟, 偷香烟, 手铐, 偷手铐, 手锯, 偷手锯, 逆转器, 偷逆转器} 修改互不干扰的状态字段，
/// 在内部节点强制按升序展开可消除 k! 倍重复排列，零精度损失。
/// 注意：自有香烟(1) 必须排在 偷香烟(2) 前，确保满血剪枝规则下升序链永远合法。
#[inline]
fn det_commute_rank(kind: ActionKind) -> Option<u8> {
    match kind {
        ActionKind::Item { item: ItemKey::Cig } => Some(1),
        ActionKind::Adrenaline { steal: ItemKey::Cig } => Some(2),
        ActionKind::Item { item: ItemKey::Cuff } => Some(3),
        ActionKind::Adrenaline {
            steal: ItemKey::Cuff,
        } => Some(4),
        ActionKind::Item { item: ItemKey::Saw } => Some(5),
        ActionKind::Adrenaline {
            steal: ItemKey::Saw,
        } => Some(6),
        ActionKind::Item { item: ItemKey::Inv } => Some(7),
        ActionKind::Adrenaline {
            steal: ItemKey::Inv,
        } => Some(8),
        _ => None,
    }
}

/// 归一化 min_det_rank：若当前状态根本没有任何 rank < min_det_rank 的可用道具，
/// 则约束实际上无效，直接归零以最大化 exact_memo 与 depth_memo 置换表命中率！
#[inline]
fn normalize_det_rank(state: &GameState, min_det_rank: u8) -> u8 {
    if min_det_rank <= 1 || state.turn != TurnOwner::Player {
        return 0;
    }
    let pi = &state.player_items;
    let di = &state.dealer_items;
    let has_adr = pi.get(ItemKey::Adrenaline) > 0;

    // 检查是否存在任何被 min_det_rank 屏蔽掉的合法道具
    if min_det_rank > 1 && pi.get(ItemKey::Cig) > 0 {
        return min_det_rank;
    }
    if min_det_rank > 2 && has_adr && di.get(ItemKey::Cig) > 0 {
        return min_det_rank;
    }
    if min_det_rank > 3 && pi.get(ItemKey::Cuff) > 0 && state.dealer_cuff == 0 {
        return min_det_rank;
    }
    if min_det_rank > 4 && has_adr && di.get(ItemKey::Cuff) > 0 && state.dealer_cuff == 0 {
        return min_det_rank;
    }
    if min_det_rank > 5 && pi.get(ItemKey::Saw) > 0 && !state.is_sawed {
        return min_det_rank;
    }
    if min_det_rank > 6 && has_adr && di.get(ItemKey::Saw) > 0 && !state.is_sawed {
        return min_det_rank;
    }
    if min_det_rank > 7 && pi.get(ItemKey::Inv) > 0 && !state.is_inverted {
        return min_det_rank;
    }
    0
}

#[derive(Clone, Copy)]
struct DepthSearchResult {
    ev: f64,
    /// true 表示已精确解至终局/换弹或精确 1.0 短路，完全无深度截断误差
    exact: bool,
    /// true 表示触及节点上限或时间上限，本层结果无效
    budget_hit: bool,
    /// true 表示返回值仅是数学上界（<= alpha 的 Star1 截断），不是精确点值
    is_upper: bool,
}

struct SearchContext<'a> {
    /// 只读共享持久精确缓存（多线程无锁并发读）
    shared_exact: &'a ExactMemo,
    /// 本线程新发现的精确状态（结束后安全合并回 shared_exact）
    local_exact: ExactMemo,
    /// 本次迭代私有的深度置换表：(val, exact, is_upper_bound)，绝不污染持久精确缓存
    depth_memo: FxHashMap<(u8, u8, StateKey), (f64, bool, bool)>,
    node_budget: usize,
    deadline: Option<Instant>,
    stop_flag: Option<&'a AtomicBool>,
    used: usize,
}

impl<'a> SearchContext<'a> {
    #[inline]
    fn get_exact(&self, key: &StateKey) -> Option<f64> {
        self.local_exact
            .get(key)
            .copied()
            .or_else(|| self.shared_exact.get(key).copied())
    }

    #[inline]
    fn insert_exact(&mut self, key: StateKey, ev: f64) {
        self.local_exact.insert(key, ev);
    }

    #[inline]
    fn check_budget(&mut self) -> bool {
        if self.used >= self.node_budget {
            return true;
        }
        // 每 1024 节点检查一次时间/停止标志，热路径零开销
        if (self.used & 1023) == 0 {
            if let Some(flag) = self.stop_flag {
                if flag.load(Ordering::Relaxed) {
                    return true;
                }
            }
            if let Some(dl) = self.deadline {
                if Instant::now() >= dl {
                    if let Some(flag) = self.stop_flag {
                        flag.store(true, Ordering::Relaxed);
                    }
                    return true;
                }
            }
        }
        false
    }
}

/// 深度受限 Expectimax 递归搜索（集成 Star1 上下界剪枝 + 同回合可交换道具去重 + 浅层手机剪枝）：
/// - 只有 min_det_rank == 0 && exact && !pruned（或确知 1.0 短路）才写入 local_exact；
/// - 任何截断或剪枝结果严禁污染持久精确缓存。
fn search_depth(
    state: &GameState,
    depth: u8,
    alpha: f64,
    min_det_rank: u8,
    allow_quiesce: bool,
    ctx: &mut SearchContext<'_>,
) -> DepthSearchResult {
    if state.dealer_hp == 0 {
        return DepthSearchResult {
            ev: 1.0,
            exact: true,
            budget_hit: false,
            is_upper: false,
        };
    }
    if state.player_hp == 0 {
        return DepthSearchResult {
            ev: 0.0,
            exact: true,
            budget_hit: false,
            is_upper: false,
        };
    }
    if state.total_shells() == 0 {
        return DepthSearchResult {
            ev: evaluate_heuristic(state),
            exact: true,
            budget_hit: false,
            is_upper: false,
        };
    }

    if depth == 0 {
        if ctx.check_budget() {
            return DepthSearchResult {
                ev: 0.0,
                exact: false,
                budget_hit: true,
                is_upper: false,
            };
        }
        ctx.used += 1;
        let ev = if allow_quiesce
            && state.turn == TurnOwner::Player
            && (state.is_sawed || state.is_inverted || state.known[0] != 0)
        {
            match quiesce_eval(state, 3, ctx) {
                Some(v) => v,
                None => {
                    return DepthSearchResult {
                        ev: 0.0,
                        exact: false,
                        budget_hit: true,
                        is_upper: false,
                    };
                }
            }
        } else {
            evaluate_heuristic(state)
        };
        return DepthSearchResult {
            ev,
            exact: false,
            budget_hit: false,
            is_upper: false,
        };
    }

    let min_det_rank = normalize_det_rank(state, min_det_rank);
    let key = serialize_state(state);
    // 读取精确缓存对任意 min_det_rank 均 100% 合法：V*(s) 必为当前状态真实最优值
    if let Some(cached) = ctx.get_exact(&key) {
        return DepthSearchResult {
            ev: cached,
            exact: true,
            budget_hit: false,
            is_upper: false,
        };
    }

    if let Some(&(cached, was_exact, is_upper)) = ctx.depth_memo.get(&(depth, min_det_rank, key)) {
        if !is_upper {
            return DepthSearchResult {
                ev: cached,
                exact: was_exact,
                budget_hit: false,
                is_upper: false,
            };
        }
        if cached <= alpha + EPS {
            return DepthSearchResult {
                ev: cached,
                exact: was_exact,
                budget_hit: false,
                is_upper: true,
            };
        }
    }

    if ctx.check_budget() {
        return DepthSearchResult {
            ev: 0.0,
            exact: false,
            budget_hit: true,
            is_upper: false,
        };
    }
    ctx.used += 1;

    // 庄家回合（Chance 节点 + 严格精确 Star1 上界剪枝）
    if state.turn == TurnOwner::Dealer {
        let step = get_dealer_step(state);
        let mut ev = 0.0;
        let mut rem_prob = 1.0;
        let mut all_exact = true;
        let mut any_upper = false;

        for b in step.slice() {
            rem_prob = (rem_prob - b.prob).max(0.0);
            let child_alpha = if alpha > EPS && b.prob > EPS {
                ((alpha - ev - rem_prob) / b.prob).max(0.0)
            } else {
                0.0
            };

            let res = search_depth(&b.next_state, depth - 1, child_alpha, 0, false, ctx);
            if res.budget_hit {
                return DepthSearchResult {
                    ev: 0.0,
                    exact: false,
                    budget_hit: true,
                    is_upper: false,
                };
            }
            ev += b.prob * res.ev;
            if !res.exact {
                all_exact = false;
            }
            if res.is_upper {
                any_upper = true;
            }

            // Star1 上界剪枝：只有当剩余分支哪怕全 1.0 也超不过 alpha 时才剪枝
            if alpha > EPS && ev + rem_prob <= alpha + EPS {
                let bound = (ev + rem_prob).min(1.0);
                ctx.depth_memo
                    .insert((depth, 0, key), (bound, all_exact, true));
                return DepthSearchResult {
                    ev: bound,
                    exact: all_exact,
                    budget_hit: false,
                    is_upper: true,
                };
            }
        }

        if all_exact && !any_upper {
            ctx.insert_exact(key, ev);
        } else {
            ctx.depth_memo
                .insert((depth, 0, key), (ev, all_exact, any_upper));
        }
        return DepthSearchResult {
            ev,
            exact: all_exact,
            budget_hit: false,
            is_upper: any_upper,
        };
    }

    // 我方回合（Max 节点 + 同回合可交换道具去重 + 严格精确 Star1 剪枝 + 浅层手机剪枝）
    let actions = get_legal_player_actions(state);
    if actions.is_empty() {
        return DepthSearchResult {
            ev: evaluate_heuristic(state),
            exact: true,
            budget_hit: false,
            is_upper: false,
        };
    }

    let mut best_ev = -1.0_f64;
    let mut cur_alpha = alpha;
    let mut best_exact = false;
    let mut all_actions_exact = true;
    let mut skipped_shallow_phone = false;

    for action in &actions {
        let next_det_rank = if let Some(rank) = det_commute_rank(action.kind) {
            if rank < min_det_rank {
                continue;
            }
            rank
        } else {
            0
        };

        if depth <= 2
            && matches!(
                action.kind,
                ActionKind::Item {
                    item: ItemKey::Phone
                } | ActionKind::Adrenaline {
                    steal: ItemKey::Phone
                }
            )
        {
            skipped_shallow_phone = true;
            continue;
        }

        let branches = get_action_transitions(state, action);
        let mut action_ev = 0.0;
        let mut rem_prob = 1.0;
        let mut action_exact = true;
        let mut action_is_upper = false;

        let use_star1 = depth >= 3 && branches.len() >= 2;
        let child_allow_quiesce = !matches!(action.kind, ActionKind::Shoot { .. });
        for b in &branches {
            rem_prob = (rem_prob - b.prob).max(0.0);
            let child_alpha = if use_star1 && cur_alpha > EPS && b.prob > EPS {
                ((cur_alpha - action_ev - rem_prob) / b.prob).max(0.0)
            } else {
                0.0
            };

            let res = search_depth(
                &b.next_state,
                depth - 1,
                child_alpha,
                next_det_rank,
                child_allow_quiesce,
                ctx,
            );
            if res.budget_hit {
                return DepthSearchResult {
                    ev: 0.0,
                    exact: false,
                    budget_hit: true,
                    is_upper: false,
                };
            }
            action_ev += b.prob * res.ev;
            if !res.exact {
                action_exact = false;
            }
            if res.is_upper {
                action_is_upper = true;
            }

            // Star1 剪枝：多分支动作上界已不可能超过 cur_alpha 时立刻砍掉剩余分支
            if use_star1 && rem_prob > EPS && cur_alpha > EPS && action_ev + rem_prob <= cur_alpha + EPS {
                action_is_upper = true;
                break;
            }
        }

        // 关键精确性保障：哪怕该动作被 Star1 剪掉了，只要它内部包含任何 depth=0 启发式分支 (!action_exact)，
        // 该上界就不是全局数学上界，必须标记 all_actions_exact = false，严禁把当前节点写入 exact_memo！
        if !action_exact {
            all_actions_exact = false;
        }

        if action_is_upper {
            continue;
        }

        if action_ev > best_ev {
            best_ev = action_ev;
            best_exact = action_exact;
            if best_ev > cur_alpha {
                cur_alpha = best_ev;
            }
        } else if (action_ev - best_ev).abs() <= EPS && action_exact {
            best_exact = true;
        }

        // 确知 1.0 短路：哪怕受限于 min_det_rank 也已经 100% 必胜，真实 V*(s) 必为 1.0！
        if best_ev >= 1.0 - EPS && best_exact {
            ctx.insert_exact(key, 1.0);
            return DepthSearchResult {
                ev: 1.0,
                exact: true,
                budget_hit: false,
                is_upper: false,
            };
        }
    }

    // Fail-low：所有动作都被证明 <= alpha
    if best_ev < 0.0 {
        let all_proved_exact = !skipped_shallow_phone && all_actions_exact;
        ctx.depth_memo
            .insert((depth, min_det_rank, key), (alpha, all_proved_exact, true));
        return DepthSearchResult {
            ev: alpha,
            exact: all_proved_exact,
            budget_hit: false,
            is_upper: true,
        };
    }

    // 只有无浅层跳过、所有动作（含被剪掉动作）均无 depth=0 启发式误差、且最优动作严格超过 alpha 时，
    // best_ev 才是 100% 精确点值！
    let node_exact = !skipped_shallow_phone && all_actions_exact && best_exact;
    let is_upper = best_ev <= alpha + EPS;

    if min_det_rank == 0 && node_exact && !is_upper {
        ctx.insert_exact(key, best_ev);
    } else {
        ctx.depth_memo
            .insert((depth, min_det_rank, key), (best_ev, node_exact, is_upper));
    }

    DepthSearchResult {
        ev: best_ev,
        exact: node_exact,
        budget_hit: false,
        is_upper,
    }
}

fn search_state_iterative(
    state: &GameState,
    exact_memo: &mut ExactMemo,
    budget: usize,
) -> (f64, bool, usize, u8) {
    let mut ctx = SearchContext {
        shared_exact: exact_memo,
        local_exact: FxHashMap::default(),
        depth_memo: FxHashMap::default(),
        node_budget: budget,
        deadline: None,
        stop_flag: None,
        used: 0,
    };

    let mut best_ev = evaluate_heuristic(state);
    let mut is_exact = false;
    let mut depth_reached = 0u8;

    for d in DEPTH_SCHEDULE {
        if ctx.used >= ctx.node_budget {
            break;
        }
        let res = search_depth(state, d, 0.0, 0, false, &mut ctx);
        if res.budget_hit {
            break;
        }
        best_ev = res.ev;
        depth_reached = d;
        if res.exact {
            is_exact = true;
            break;
        }
    }

    let used = ctx.used;
    let new_exact = ctx.local_exact;
    exact_memo.extend(new_exact);

    (best_ev, !is_exact, used, depth_reached)
}

#[inline]
fn eval_post_shot(state: &GameState) -> f64 {
    if state.dealer_hp == 0 {
        1.0
    } else if state.player_hp == 0 {
        0.0
    } else {
        evaluate_heuristic(state)
    }
}

/// 零堆分配连招静止搜索（Quiescence Extension）：
/// 仅在 depth == 0 且处于我方“连招未结算态”（已锯管 / 已盲逆转 / 已看穿第 1 发）时触发，
/// 把当前这一发子弹的剩余收尾连招（如 看空→逆转→锯管→开枪，或 锯管→偷放大镜→开枪）完整结算，
/// 彻底消除固定步数截断造成的地平线短视（不会为了抢早 1 步开枪而盲锯或盲逆转）。
fn quiesce_eval(state: &GameState, q_depth: u8, ctx: &mut SearchContext<'_>) -> Option<f64> {
    if state.dealer_hp == 0 {
        return Some(1.0);
    }
    if state.player_hp == 0 {
        return Some(0.0);
    }
    if state.total_shells() == 0
        || q_depth == 0
        || state.turn != TurnOwner::Player
        || !(state.is_sawed || state.is_inverted || state.known[0] != 0)
    {
        return Some(evaluate_heuristic(state));
    }

    if ctx.check_budget() {
        return None;
    }
    ctx.used += 1;

    let p_live = get_true_slot0_live_prob(state);
    let pi = &state.player_items;
    let di = &state.dealer_items;
    let has_adr = pi.get(ItemKey::Adrenaline) > 0;
    let mut best = 0.0_f64;

    if p_live >= 1.0 - EPS {
        // 1. 确切实弹：直接朝庄家开枪结算本发
        let ns_shoot = apply_shot(state, TurnOwner::Player, TurnOwner::Dealer, true);
        best = best.max(eval_post_shot(&ns_shoot));
        if best >= 1.0 - EPS {
            return Some(1.0);
        }

        // 2. 若未锯管且庄家血量 > 1，尝试先锯管（自有 / 肾上腺素偷）再开枪
        if !state.is_sawed && state.dealer_hp > 1 && q_depth >= 2 {
            if pi.get(ItemKey::Saw) > 0 {
                let mut base = *state;
                base.player_items.dec(ItemKey::Saw);
                base.is_sawed = true;
                let v = quiesce_eval(&base, q_depth - 1, ctx)?;
                best = best.max(v);
                if best >= 1.0 - EPS {
                    return Some(1.0);
                }
            }
            if has_adr && di.get(ItemKey::Saw) > 0 {
                let mut base = *state;
                base.player_items.dec(ItemKey::Adrenaline);
                base.dealer_items.dec(ItemKey::Saw);
                base.is_sawed = true;
                let v = quiesce_eval(&base, q_depth - 1, ctx)?;
                best = best.max(v);
                if best >= 1.0 - EPS {
                    return Some(1.0);
                }
            }
        }
        return Some(best);
    }

    if p_live <= EPS {
        // 1. 确切空弹：朝自己开枪保回合（会重置手锯）
        let ns_self = apply_shot(state, TurnOwner::Player, TurnOwner::Player, false);
        best = best.max(eval_post_shot(&ns_self));

        // 2. 逆转为实弹（自有或偷取）后继续结算本发（如 逆转 → 锯管 → 打庄家）
        if !state.is_inverted && q_depth >= 2 {
            if pi.get(ItemKey::Inv) > 0 {
                let mut base = *state;
                base.player_items.dec(ItemKey::Inv);
                let ns_inv = apply_inverter_effect(&base, TurnOwner::Player);
                let v = quiesce_eval(&ns_inv, q_depth - 1, ctx)?;
                best = best.max(v);
                if best >= 1.0 - EPS {
                    return Some(1.0);
                }
            }
            if has_adr && di.get(ItemKey::Inv) > 0 {
                let mut base = *state;
                base.player_items.dec(ItemKey::Adrenaline);
                base.dealer_items.dec(ItemKey::Inv);
                let ns_inv = apply_inverter_effect(&base, TurnOwner::Player);
                let v = quiesce_eval(&ns_inv, q_depth - 1, ctx)?;
                best = best.max(v);
                if best >= 1.0 - EPS {
                    return Some(1.0);
                }
            }
        }

        // 3. 已锯管遇确切空弹时，喝啤酒退弹保留手锯并继续结算下一发
        if state.is_sawed && pi.get(ItemKey::Beer) > 0 {
            let mut base = *state;
            base.player_items.dec(ItemKey::Beer);
            let ns_beer = pop_slot0(&base, false, false);
            let v = if ns_beer.total_shells() > 0 && q_depth >= 2 {
                quiesce_eval(&ns_beer, q_depth - 1, ctx)?
            } else {
                eval_post_shot(&ns_beer)
            };
            best = best.max(v);
        }

        return Some(best);
    }

    // 第 1 发仍为随机（仅在已锯管或已盲逆转且未看弹时进入）：强制结算本发，杜绝虚高残局分
    let d_live = apply_shot(state, TurnOwner::Player, TurnOwner::Dealer, true);
    let d_blank = apply_shot(state, TurnOwner::Player, TurnOwner::Dealer, false);
    let ev_dealer = p_live * eval_post_shot(&d_live) + (1.0 - p_live) * eval_post_shot(&d_blank);
    best = best.max(ev_dealer);

    let s_live = apply_shot(state, TurnOwner::Player, TurnOwner::Player, true);
    let s_blank = apply_shot(state, TurnOwner::Player, TurnOwner::Player, false);
    let ev_self = p_live * eval_post_shot(&s_live) + (1.0 - p_live) * eval_post_shot(&s_blank);
    best = best.max(ev_self);

    if state.known[0] == 0 && q_depth >= 2 {
        if pi.get(ItemKey::Mag) > 0 {
            let mut base = *state;
            base.player_items.dec(ItemKey::Mag);
            let ns_live = resolve_mag_reveal(&base, TurnOwner::Player, true);
            let ns_blank = resolve_mag_reveal(&base, TurnOwner::Player, false);
            let v_live = quiesce_eval(&ns_live, q_depth - 1, ctx)?;
            let v_blank = quiesce_eval(&ns_blank, q_depth - 1, ctx)?;
            best = best.max(p_live * v_live + (1.0 - p_live) * v_blank);
        }
        if has_adr && di.get(ItemKey::Mag) > 0 {
            let mut base = *state;
            base.player_items.dec(ItemKey::Adrenaline);
            base.dealer_items.dec(ItemKey::Mag);
            let ns_live = resolve_mag_reveal(&base, TurnOwner::Player, true);
            let ns_blank = resolve_mag_reveal(&base, TurnOwner::Player, false);
            let v_live = quiesce_eval(&ns_live, q_depth - 1, ctx)?;
            let v_blank = quiesce_eval(&ns_blank, q_depth - 1, ctx)?;
            best = best.max(p_live * v_live + (1.0 - p_live) * v_blank);
        }
        if state.is_sawed && !state.is_inverted && pi.get(ItemKey::Inv) > 0 {
            let mut base = *state;
            base.player_items.dec(ItemKey::Inv);
            let ns_inv = apply_inverter_effect(&base, TurnOwner::Player);
            let v = quiesce_eval(&ns_inv, q_depth - 1, ctx)?;
            best = best.max(v);
        }
    }

    Some(best)
}

/// 平分破局优先级（值越小越优先，绝不改变真实 EV 胜率，仅在 EV 差距 <= 1e-5 时生效）：
/// 原则：先直接斩杀 -> 先不开道具开枪 -> 先获取情报(放大镜/偷放大镜/手机) -> 先控制/回血 -> 再做锯管/已知逆转/啤酒 -> 最后才盲逆转
fn tie_break_rank(state: &GameState, action: &Action, branches: &[ActionBranch]) -> u8 {
    if !branches.is_empty() && branches.iter().all(|b| b.next_state.dealer_hp == 0) {
        return 0;
    }

    let player_can_heal = !state.wire_cut_player && state.player_hp < state.max_hp;
    let slot0_unknown = state.known[0] == 0;
    let slot0_stochastic = is_prob_stochastic(get_true_slot0_live_prob(state));

    match action.kind {
        ActionKind::Shoot {
            target: ShootTarget::Dealer,
        } => 1,
        ActionKind::Shoot {
            target: ShootTarget::SelfTarget,
        } => 2,
        ActionKind::Item {
            item: ItemKey::Mag | ItemKey::Phone,
        } => 3,
        ActionKind::Adrenaline {
            steal: ItemKey::Mag,
        } if slot0_unknown && slot0_stochastic => 3,
        ActionKind::Adrenaline {
            steal: ItemKey::Phone,
        } => 3,
        ActionKind::Item {
            item: ItemKey::Cuff,
        }
        | ActionKind::Adrenaline {
            steal: ItemKey::Cuff,
        } => 4,
        ActionKind::Item {
            item: ItemKey::Cig | ItemKey::Med,
        } => {
            if player_can_heal {
                4
            } else {
                8
            }
        }
        ActionKind::Adrenaline {
            steal: ItemKey::Cig | ItemKey::Med,
        } => {
            if player_can_heal {
                4
            } else {
                7
            }
        }
        ActionKind::Item { item: ItemKey::Inv }
        | ActionKind::Adrenaline {
            steal: ItemKey::Inv,
        } if slot0_unknown && !state.is_inverted && slot0_stochastic => 6,
        ActionKind::Item { .. } => 5,
        ActionKind::Adrenaline { .. } => 5,
    }
}

fn get_follow_up_label(
    next_state: &GameState,
    exact_memo: &mut ExactMemo,
    follow_up_budget: usize,
) -> Option<String> {
    if next_state.dealer_hp == 0 {
        return Some("击杀庄家（胜利）".into());
    }
    if next_state.player_hp == 0 {
        return Some("我方阵亡（失败）".into());
    }
    if next_state.total_shells() == 0 {
        return Some("弹匣打空，进入下一轮".into());
    }
    if next_state.turn == TurnOwner::Dealer {
        return Some("进入庄家回合".into());
    }

    let actions = get_legal_player_actions(next_state);
    if actions.is_empty() {
        return None;
    }

    let branches_per_action: Vec<Vec<ActionBranch>> = actions
        .iter()
        .map(|a| get_action_transitions(next_state, a))
        .collect();
    let mut best_label = actions[0].label.clone();

    let mut ctx = SearchContext {
        shared_exact: exact_memo,
        local_exact: FxHashMap::default(),
        depth_memo: FxHashMap::default(),
        node_budget: (actions.len() * 2).max(follow_up_budget),
        deadline: None,
        stop_flag: None,
        used: 0,
    };

    for d in DEPTH_SCHEDULE {
        let mut iter_best_ev = -1.0_f64;
        let mut iter_best_tb = u8::MAX;
        let mut iter_best_label = actions[0].label.clone();
        let mut all_exact = true;
        let mut aborted = false;

        for (i, branches) in branches_per_action.iter().enumerate() {
            let mut ev = 0.0;
            let mut rem_prob = 1.0;
            let mut pruned = false;
            let allow_q = !matches!(actions[i].kind, ActionKind::Shoot { .. });
            for b in branches {
                rem_prob = (rem_prob - b.prob).max(0.0);
                let res = search_depth(&b.next_state, d - 1, 0.0, 0, allow_q, &mut ctx);
                if res.budget_hit {
                    aborted = true;
                    break;
                }
                ev += b.prob * res.ev;
                if !res.exact {
                    all_exact = false;
                }
                if iter_best_ev > EPS && ev + rem_prob < iter_best_ev - TIE_EPS {
                    pruned = true;
                    break;
                }
            }
            if aborted {
                break;
            }
            if pruned {
                continue;
            }
            let tb = tie_break_rank(next_state, &actions[i], branches);
            if ev > iter_best_ev + TIE_EPS
                || ((ev - iter_best_ev).abs() <= TIE_EPS && tb < iter_best_tb)
            {
                iter_best_ev = ev;
                iter_best_tb = tb;
                iter_best_label = actions[i].label.clone();
            }
        }

        if aborted {
            break;
        }
        best_label = iter_best_label;
        if all_exact {
            break;
        }
    }

    let new_exact = ctx.local_exact;
    exact_memo.extend(new_exact);

    Some(best_label)
}

#[allow(dead_code)]
pub fn solve(state: &GameState) -> SolveResult {
    let mut memo = ExactMemo::default();
    solve_with_options(state, DEFAULT_NODE_BUDGET, &mut memo)
}

/// 单线程固定节点预算求解（保留供单测与精确预算基准使用）
pub fn solve_with_options(
    state: &GameState,
    node_budget: usize,
    exact_memo: &mut ExactMemo,
) -> SolveResult {
    let t0 = Instant::now();
    let slot0_live_prob = get_true_slot0_live_prob(state);

    if let Some(term) = check_terminal(state, t0, slot0_live_prob) {
        return term;
    }

    let total_budget = node_budget.max(1);

    if state.turn == TurnOwner::Dealer {
        let (ev, truncated, nodes_used, depth_reached) =
            search_state_iterative(state, exact_memo, total_budget);
        return SolveResult {
            terminal: None,
            state_ev: ev,
            ms: t0.elapsed().as_secs_f64() * 1000.0,
            nodes_visited: nodes_used,
            depth_reached,
            threads_used: 1,
            truncated,
            slot0_live_prob,
            ranked: Vec::new(),
            top_branches: Vec::new(),
        };
    }

    let actions = get_legal_player_actions(state);
    let branches_per_action: Vec<Vec<ActionBranch>> = actions
        .iter()
        .map(|a| get_action_transitions(state, a))
        .collect();

    solve_action_list_sequential(
        state,
        actions,
        branches_per_action,
        total_budget,
        exact_memo,
        t0,
        slot0_live_prob,
    )
}

/// 多核并行时间预算深度求解（实机悬浮窗与自动托管主引擎）：
/// - 充分利用多核 CPU（例如 24C/32T），对根节点每个候选动作并发跑统一深度 IDDFS；
/// - 内置 Star1 上下界剪枝 + 同回合可交换道具去重 + 无锁共享精确缓存读取；
/// - 严格只在整层深度跑完才统一提交所有非 exact 动作的新深度估值，保证零排行失真；
/// - 严禁将任何截断或剪枝结果写入持久 exact_memo。
pub fn solve_deep_parallel(
    state: &GameState,
    time_budget_ms: u64,
    exact_memo: &mut ExactMemo,
) -> SolveResult {
    let t0 = Instant::now();
    let slot0_live_prob = get_true_slot0_live_prob(state);

    if let Some(term) = check_terminal(state, t0, slot0_live_prob) {
        return term;
    }

    if state.turn == TurnOwner::Dealer {
        let (ev, truncated, nodes_used, depth_reached) =
            search_state_iterative(state, exact_memo, 400_000);
        return SolveResult {
            terminal: None,
            state_ev: ev,
            ms: t0.elapsed().as_secs_f64() * 1000.0,
            nodes_visited: nodes_used,
            depth_reached,
            threads_used: 1,
            truncated,
            slot0_live_prob,
            ranked: Vec::new(),
            top_branches: Vec::new(),
        };
    }

    let actions = get_legal_player_actions(state);
    let branches_per_action: Vec<Vec<ActionBranch>> = actions
        .iter()
        .map(|a| get_action_transitions(state, a))
        .collect();

    solve_action_list_parallel(
        state,
        actions,
        branches_per_action,
        time_budget_ms.max(10),
        exact_memo,
        t0,
        slot0_live_prob,
    )
}

/// 专门用于已注射肾上腺素（StealItem 阶段）的求解器（支持单测与多线程实机）
#[allow(dead_code)]
pub fn solve_adrenaline_steal(
    state: &GameState,
    avail_dealer: &[String],
    node_budget: usize,
    exact_memo: &mut ExactMemo,
) -> SolveResult {
    let t0 = Instant::now();
    let slot0_live_prob = get_true_slot0_live_prob(state);
    let total_budget = node_budget.max(1);

    let actions = get_steal_choice_actions(state, avail_dealer);
    let branches_per_action: Vec<Vec<ActionBranch>> = actions
        .iter()
        .map(|a| match a.kind {
            ActionKind::Adrenaline { steal } => get_steal_only_transitions(state, steal),
            _ => Vec::new(),
        })
        .collect();

    solve_action_list_sequential(
        state,
        actions,
        branches_per_action,
        total_budget,
        exact_memo,
        t0,
        slot0_live_prob,
    )
}

pub fn solve_adrenaline_steal_parallel(
    state: &GameState,
    avail_dealer: &[String],
    time_budget_ms: u64,
    exact_memo: &mut ExactMemo,
) -> SolveResult {
    let t0 = Instant::now();
    let slot0_live_prob = get_true_slot0_live_prob(state);

    let actions = get_steal_choice_actions(state, avail_dealer);
    let branches_per_action: Vec<Vec<ActionBranch>> = actions
        .iter()
        .map(|a| match a.kind {
            ActionKind::Adrenaline { steal } => get_steal_only_transitions(state, steal),
            _ => Vec::new(),
        })
        .collect();

    solve_action_list_parallel(
        state,
        actions,
        branches_per_action,
        time_budget_ms.max(10),
        exact_memo,
        t0,
        slot0_live_prob,
    )
}

fn check_terminal(state: &GameState, t0: Instant, slot0_live_prob: f64) -> Option<SolveResult> {
    if state.dealer_hp == 0 {
        return Some(SolveResult {
            terminal: Some(TerminalKind::Win),
            state_ev: 1.0,
            ms: t0.elapsed().as_secs_f64() * 1000.0,
            nodes_visited: 0,
            depth_reached: 0,
            threads_used: 1,
            truncated: false,
            slot0_live_prob,
            ranked: Vec::new(),
            top_branches: Vec::new(),
        });
    }
    if state.player_hp == 0 {
        return Some(SolveResult {
            terminal: Some(TerminalKind::Loss),
            state_ev: 0.0,
            ms: t0.elapsed().as_secs_f64() * 1000.0,
            nodes_visited: 0,
            depth_reached: 0,
            threads_used: 1,
            truncated: false,
            slot0_live_prob,
            ranked: Vec::new(),
            top_branches: Vec::new(),
        });
    }
    if state.total_shells() == 0 {
        return Some(SolveResult {
            terminal: Some(TerminalKind::Reload),
            state_ev: evaluate_heuristic(state),
            ms: t0.elapsed().as_secs_f64() * 1000.0,
            nodes_visited: 0,
            depth_reached: 0,
            threads_used: 1,
            truncated: false,
            slot0_live_prob: 0.0,
            ranked: Vec::new(),
            top_branches: Vec::new(),
        });
    }
    None
}

fn init_depth0(
    branches_per_action: &[Vec<ActionBranch>],
    exact_memo: &ExactMemo,
) -> (Vec<f64>, Vec<Vec<f64>>, Vec<bool>, Vec<usize>) {
    let n = branches_per_action.len();
    let mut best_evs = vec![0.0_f64; n];
    let mut best_branch_vals: Vec<Vec<f64>> = vec![Vec::new(); n];
    let mut action_exact = vec![false; n];
    let mut action_nodes = vec![0usize; n];

    for i in 0..n {
        let branches = &branches_per_action[i];
        let mut ev0 = 0.0;
        let mut exact0 = true;
        let mut vals0 = Vec::with_capacity(branches.len());

        for b in branches {
            let ns = &b.next_state;
            let val = if ns.dealer_hp == 0 {
                1.0
            } else if ns.player_hp == 0 {
                0.0
            } else if ns.total_shells() == 0 {
                evaluate_heuristic(ns)
            } else if let Some(&cached) = exact_memo.get(&serialize_state(ns)) {
                cached
            } else {
                exact0 = false;
                evaluate_heuristic(ns)
            };
            vals0.push(val);
            ev0 += b.prob * val;
        }

        best_evs[i] = ev0;
        best_branch_vals[i] = vals0;
        action_exact[i] = exact0;
        action_nodes[i] = branches.len();
    }

    (best_evs, best_branch_vals, action_exact, action_nodes)
}

fn solve_action_list_sequential(
    state: &GameState,
    actions: Vec<Action>,
    branches_per_action: Vec<Vec<ActionBranch>>,
    total_budget: usize,
    exact_memo: &mut ExactMemo,
    t0: Instant,
    slot0_live_prob: f64,
) -> SolveResult {
    let n = actions.len();
    let (mut best_evs, mut best_branch_vals, mut action_exact, mut action_nodes) =
        init_depth0(&branches_per_action, exact_memo);

    let mut ctx = SearchContext {
        shared_exact: exact_memo,
        local_exact: FxHashMap::default(),
        depth_memo: FxHashMap::default(),
        node_budget: total_budget,
        deadline: None,
        stop_flag: None,
        used: 0,
    };

    let mut depth_reached = 0u8;

    for d in DEPTH_SCHEDULE {
        let remaining_indices: Vec<usize> = (0..n).filter(|&i| !action_exact[i]).collect();
        if remaining_indices.is_empty() || ctx.used >= ctx.node_budget {
            break;
        }

        let mut iter_evs: Vec<(usize, f64, Vec<f64>, bool)> =
            Vec::with_capacity(remaining_indices.len());
        let mut iter_aborted = false;

        for &idx in &remaining_indices {
            let branches = &branches_per_action[idx];
            let nodes_before = ctx.used;

            let mut ev = 0.0;
            let mut all_branches_exact = true;
            let mut vals = Vec::with_capacity(branches.len());

            let allow_q = !matches!(actions[idx].kind, ActionKind::Shoot { .. });
            for b in branches {
                let res = search_depth(&b.next_state, d, 0.0, 0, allow_q, &mut ctx);
                if res.budget_hit {
                    iter_aborted = true;
                    break;
                }
                vals.push(res.ev);
                ev += b.prob * res.ev;
                if !res.exact {
                    all_branches_exact = false;
                }
            }

            action_nodes[idx] += ctx.used - nodes_before;
            if iter_aborted {
                break;
            }

            if all_branches_exact {
                best_evs[idx] = ev;
                best_branch_vals[idx] = vals.clone();
                action_exact[idx] = true;
            }

            iter_evs.push((idx, ev, vals, all_branches_exact));
        }

        if !iter_aborted {
            depth_reached = d;
            for (idx, ev, vals, is_exact) in iter_evs {
                best_evs[idx] = ev;
                best_branch_vals[idx] = vals;
                action_exact[idx] = is_exact;
            }
        } else {
            break;
        }
    }

    let nodes_visited = ctx.used;
    let new_exact = ctx.local_exact;
    exact_memo.extend(new_exact);

    finalize_solve_result(
        state,
        actions,
        branches_per_action,
        best_evs,
        best_branch_vals,
        action_exact,
        action_nodes,
        nodes_visited,
        depth_reached,
        1,
        total_budget,
        exact_memo,
        t0,
        slot0_live_prob,
    )
}

fn solve_action_list_parallel(
    state: &GameState,
    actions: Vec<Action>,
    branches_per_action: Vec<Vec<ActionBranch>>,
    time_budget_ms: u64,
    exact_memo: &mut ExactMemo,
    t0: Instant,
    slot0_live_prob: f64,
) -> SolveResult {
    let n = actions.len();
    let (mut best_evs, mut best_branch_vals, mut action_exact, mut action_nodes) =
        init_depth0(&branches_per_action, exact_memo);

    let deadline = t0 + Duration::from_millis(time_budget_ms);
    let max_hw_threads = std::thread::available_parallelism()
        .map(|p| p.get())
        .unwrap_or(4)
        .min(24);

    let mut total_nodes_visited = 0usize;
    let mut depth_reached = 0u8;
    let mut max_threads_used = 1usize;

    for d in DEPTH_SCHEDULE {
        let remaining_indices: Vec<usize> = (0..n).filter(|&i| !action_exact[i]).collect();
        if remaining_indices.is_empty() || Instant::now() >= deadline {
            break;
        }

        let stop_flag = AtomicBool::new(false);
        let shared_ref: &ExactMemo = exact_memo;
        let actions_ref: &[Action] = &actions;
        let branches_ref: &[Vec<ActionBranch>] = &branches_per_action;

        // 浅层（d <= 2）直接单线程瞬秒（避免起线程开销），深层（d >= 3）按根节点动作满核并行！
        let use_parallel = d >= 3 && remaining_indices.len() >= 2 && max_hw_threads >= 2;

        struct WorkerOut {
            idx: usize,
            ev: f64,
            vals: Vec<f64>,
            exact: bool,
            aborted: bool,
            nodes: usize,
            local_exact: ExactMemo,
        }

        let results: Vec<WorkerOut> = if !use_parallel {
            let mut ctx = SearchContext {
                shared_exact: shared_ref,
                local_exact: FxHashMap::default(),
                depth_memo: FxHashMap::default(),
                node_budget: usize::MAX,
                deadline: Some(deadline),
                stop_flag: Some(&stop_flag),
                used: 0,
            };
            let mut outs = Vec::with_capacity(remaining_indices.len());
            for &idx in &remaining_indices {
                let branches = &branches_ref[idx];
                let before = ctx.used;
                let mut ev = 0.0;
                let mut all_ex = true;
                let mut vals = Vec::with_capacity(branches.len());
                let mut aborted = false;

                let allow_q = !matches!(actions_ref[idx].kind, ActionKind::Shoot { .. });
                for b in branches {
                    let res = search_depth(&b.next_state, d, 0.0, 0, allow_q, &mut ctx);
                    if res.budget_hit {
                        aborted = true;
                        break;
                    }
                    vals.push(res.ev);
                    ev += b.prob * res.ev;
                    if !res.exact {
                        all_ex = false;
                    }
                }
                outs.push(WorkerOut {
                    idx,
                    ev,
                    vals,
                    exact: all_ex && !aborted,
                    aborted,
                    nodes: ctx.used - before,
                    local_exact: FxHashMap::default(),
                });
                if aborted {
                    break;
                }
            }
            if let Some(last) = outs.last_mut() {
                last.local_exact = ctx.local_exact;
            }
            outs
        } else {
            let worker_count = remaining_indices.len().min(max_hw_threads);
            max_threads_used = max_threads_used.max(worker_count);

            // 按线程数轮询切分动作（或 1 动作 1 线程，在 24C/32T 上所有 15 个根动作同时开跑！）
            let mut buckets: Vec<Vec<usize>> = vec![Vec::new(); worker_count];
            for (pos, &idx) in remaining_indices.iter().enumerate() {
                buckets[pos % worker_count].push(idx);
            }

            let stop_ref = &stop_flag;
            std::thread::scope(|s| {
                let handles: Vec<_> = buckets
                    .into_iter()
                    .map(|bucket| {
                        s.spawn(move || {
                            let mut ctx = SearchContext {
                                shared_exact: shared_ref,
                                local_exact: FxHashMap::default(),
                                depth_memo: FxHashMap::default(),
                                node_budget: usize::MAX,
                                deadline: Some(deadline),
                                stop_flag: Some(stop_ref),
                                used: 0,
                            };
                            let mut outs = Vec::with_capacity(bucket.len());
                            for idx in bucket {
                                let branches = &branches_ref[idx];
                                let before = ctx.used;
                                let mut ev = 0.0;
                                let mut all_ex = true;
                                let mut vals = Vec::with_capacity(branches.len());
                                let mut aborted = false;

                                let allow_q =
                                    !matches!(actions_ref[idx].kind, ActionKind::Shoot { .. });
                                for b in branches {
                                    let res = search_depth(
                                        &b.next_state,
                                        d,
                                        0.0,
                                        0,
                                        allow_q,
                                        &mut ctx,
                                    );
                                    if res.budget_hit {
                                        aborted = true;
                                        break;
                                    }
                                    vals.push(res.ev);
                                    ev += b.prob * res.ev;
                                    if !res.exact {
                                        all_ex = false;
                                    }
                                }
                                outs.push(WorkerOut {
                                    idx,
                                    ev,
                                    vals,
                                    exact: all_ex && !aborted,
                                    aborted,
                                    nodes: ctx.used - before,
                                    local_exact: FxHashMap::default(),
                                });
                                if aborted {
                                    break;
                                }
                            }
                            if let Some(last) = outs.last_mut() {
                                last.local_exact = ctx.local_exact;
                            }
                            outs
                        })
                    })
                    .collect();

                let mut all_outs = Vec::with_capacity(remaining_indices.len());
                for h in handles {
                    if let Ok(mut chunk) = h.join() {
                        all_outs.append(&mut chunk);
                    }
                }
                all_outs
            })
        };

        let mut iter_aborted = results.len() < remaining_indices.len();
        for out in &results {
            total_nodes_visited += out.nodes;
            action_nodes[out.idx] += out.nodes;
            if out.aborted {
                iter_aborted = true;
            }
        }

        // 先合并各线程新算出的精确状态（仅包含非截断精确结果，绝对零污染）
        let mut commit_list = Vec::with_capacity(results.len());
        for out in results {
            exact_memo.extend(out.local_exact);
            if !out.aborted {
                if out.exact {
                    best_evs[out.idx] = out.ev;
                    best_branch_vals[out.idx] = out.vals.clone();
                    action_exact[out.idx] = true;
                }
                commit_list.push((out.idx, out.ev, out.vals, out.exact));
            }
        }

        if !iter_aborted {
            depth_reached = d;
            for (idx, ev, vals, is_exact) in commit_list {
                best_evs[idx] = ev;
                best_branch_vals[idx] = vals;
                action_exact[idx] = is_exact;
            }
        } else {
            break;
        }
    }

    finalize_solve_result(
        state,
        actions,
        branches_per_action,
        best_evs,
        best_branch_vals,
        action_exact,
        action_nodes,
        total_nodes_visited,
        depth_reached,
        max_threads_used,
        40_000,
        exact_memo,
        t0,
        slot0_live_prob,
    )
}

#[allow(clippy::too_many_arguments)]
fn finalize_solve_result(
    state: &GameState,
    actions: Vec<Action>,
    branches_per_action: Vec<Vec<ActionBranch>>,
    best_evs: Vec<f64>,
    best_branch_vals: Vec<Vec<f64>>,
    action_exact: Vec<bool>,
    action_nodes: Vec<usize>,
    nodes_visited: usize,
    depth_reached: u8,
    threads_used: usize,
    follow_up_ref_budget: usize,
    exact_memo: &mut ExactMemo,
    t0: Instant,
    slot0_live_prob: f64,
) -> SolveResult {
    let mut any_truncated = false;
    let mut indexed: Vec<(usize, u8, RankedAction)> = actions
        .into_iter()
        .enumerate()
        .map(|(idx, action)| {
            let truncated = !action_exact[idx];
            if truncated {
                any_truncated = true;
            }
            let tb = tie_break_rank(state, &action, &branches_per_action[idx]);
            (
                idx,
                tb,
                RankedAction {
                    action,
                    ev: best_evs[idx],
                    truncated,
                    nodes_used: action_nodes[idx],
                },
            )
        })
        .collect();

    indexed.sort_by(|a, b| {
        let diff = b.2.ev - a.2.ev;
        if diff.abs() > TIE_EPS {
            diff.partial_cmp(&0.0).unwrap_or(std::cmp::Ordering::Equal)
        } else if a.2.truncated != b.2.truncated {
            if a.2.truncated {
                std::cmp::Ordering::Greater
            } else {
                std::cmp::Ordering::Less
            }
        } else if a.1 != b.1 {
            a.1.cmp(&b.1)
        } else {
            a.0.cmp(&b.0)
        }
    });

    let mut top_branches = Vec::new();
    if let Some((best_idx, _, _)) = indexed.first() {
        let branches = &branches_per_action[*best_idx];
        let branch_vals = &best_branch_vals[*best_idx];
        if branches.len() > 1 {
            let total_fu = (follow_up_ref_budget / 12).clamp(200, 2400);
            let per_branch_fu = (total_fu / branches.len()).max(60);
            for (j, b) in branches.iter().enumerate() {
                if let Some(outcome) = b.outcome {
                    top_branches.push(OutcomeBranch {
                        name: b.name.clone(),
                        prob: b.prob,
                        follow_up: get_follow_up_label(&b.next_state, exact_memo, per_branch_fu),
                        val: branch_vals[j],
                        outcome,
                    });
                }
            }
        }
    }

    let ranked: Vec<RankedAction> = indexed.into_iter().map(|(_, _, r)| r).collect();
    let state_ev = ranked
        .first()
        .map(|r| r.ev)
        .unwrap_or_else(|| evaluate_heuristic(state));

    SolveResult {
        terminal: None,
        state_ev,
        ms: t0.elapsed().as_secs_f64() * 1000.0,
        nodes_visited,
        depth_reached,
        threads_used,
        truncated: any_truncated,
        slot0_live_prob,
        ranked,
        top_branches,
    }
}
