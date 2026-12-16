pub mod constants;
pub mod dealer_ai;
pub mod heuristic;
pub mod probability;
pub mod solver;
pub mod transition;
pub mod types;

pub use constants::*;
#[cfg(test)]
pub use heuristic::*;
pub use probability::{deduce_slot_display, get_true_slot0_live_prob};
#[cfg(test)]
pub use probability::{pop_slot0, resolve_mag_reveal, validate_state};
pub use solver::*;
#[cfg(test)]
pub use transition::*;
pub use types::*;

#[cfg(test)]
mod tests {
    use super::*;

    fn base_state() -> GameState {
        GameState {
            max_hp: 4,
            player_hp: 4,
            dealer_hp: 4,
            live: 1,
            blank: 1,
            known: [0; MAX_SHELLS],
            dealer_slot0: DealerSlot0::Unknown,
            is_inverted: false,
            is_sawed: false,
            dealer_cuff: 0,
            player_cuff: 0,
            turn: TurnOwner::Player,
            is_endless: true,
            wire_cut_player: false,
            wire_cut_dealer: false,
            player_items: ItemCounts::empty(),
            dealer_items: ItemCounts::empty(),
        }
    }

    fn approx_eq(a: f64, b: f64, tol: f64) {
        assert!(
            (a - b).abs() <= tol,
            "expected {a} to be within {tol} of {b}"
        );
    }

    #[test]
    fn phone_conditional_prob_and_inversion() {
        let mut s = base_state();
        s.live = 2;
        s.blank = 2;
        s.known = [0, 1, 1, 0, 0, 0, 0, 0];
        assert!(validate_state(&s).is_ok());
        approx_eq(get_true_slot0_live_prob(&s), 0.0, 1e-12);

        s.is_inverted = true;
        approx_eq(get_true_slot0_live_prob(&s), 1.0, 1e-12);
    }

    #[test]
    fn deduce_slot_display_infers_remaining_blanks_and_inverted_slot0() {
        let mut s = base_state();
        s.live = 2;
        s.blank = 2;
        s.known = [0, 1, 1, 0, 0, 0, 0, 0];
        let d = deduce_slot_display(&s);
        assert_eq!(d[0], SlotDisplay::DeducedBlank);
        assert_eq!(d[1], SlotDisplay::KnownLive);
        assert_eq!(d[2], SlotDisplay::KnownLive);
        assert_eq!(d[3], SlotDisplay::DeducedBlank);
        assert_eq!(d[4], SlotDisplay::Empty);

        s.is_inverted = true;
        let d_inv = deduce_slot_display(&s);
        assert_eq!(d_inv[0], SlotDisplay::DeducedLive);
        assert_eq!(d_inv[3], SlotDisplay::DeducedBlank);

        // 全空弹自动全部推断为 DeducedBlank
        s.live = 0;
        s.blank = 2;
        s.known = [0; MAX_SHELLS];
        s.is_inverted = false;
        let d_all_blank = deduce_slot_display(&s);
        assert_eq!(d_all_blank[0], SlotDisplay::DeducedBlank);
        assert_eq!(d_all_blank[1], SlotDisplay::DeducedBlank);
        assert_eq!(d_all_blank[2], SlotDisplay::Empty);
    }

    #[test]
    fn tie_breaker_prefers_direct_lethal_over_wasting_full_hp_cig_or_items() {
        let mut s = base_state();
        s.max_hp = 4;
        s.player_hp = 4; // 满血
        s.dealer_hp = 1; // 1 血必杀
        s.live = 1;
        s.blank = 0;
        s.player_items.set(ItemKey::Cig, 1);
        s.player_items.set(ItemKey::Saw, 1);
        s.player_items.set(ItemKey::Cuff, 1);
        s.player_items.set(ItemKey::Adrenaline, 1);
        s.dealer_items.set(ItemKey::Cig, 1);
        s.dealer_items.set(ItemKey::Adrenaline, 1);

        let res = solve(&s);
        assert_eq!(
            res.ranked[0].action.kind,
            ActionKind::Shoot {
                target: ShootTarget::Dealer
            },
            "Direct lethal shot must beat wasting full-HP cig/items on 100% tie, got {:?}",
            res.ranked[0].action
        );
        approx_eq(res.ranked[0].ev, 1.0, 1e-12);
    }

    #[test]
    fn story_vs_endless_dealer_model_difference() {
        // 3实1空、双方1血、庄家回合：
        // - 无尽模式庄家数实空比 -> 100% 打玩家 -> 只有 25% 空弹让玩家翻盘
        // - 剧情模式庄家不数比例 -> 50% 打自己(75% 自爆) -> 玩家胜率明显高于无尽模式
        let mut endless_s = base_state();
        endless_s.player_hp = 1;
        endless_s.dealer_hp = 1;
        endless_s.live = 3;
        endless_s.blank = 1;
        endless_s.turn = TurnOwner::Dealer;
        endless_s.is_endless = true;

        let mut story_s = endless_s;
        story_s.is_endless = false;

        let res_endless = solve(&endless_s);
        let res_story = solve(&story_s);
        approx_eq(res_endless.state_ev, 0.25, 1e-12);
        assert!(
            res_story.state_ev > res_endless.state_ev + 0.2,
            "story ev ({}) should be much higher than endless ev ({})",
            res_story.state_ev,
            res_endless.state_ev
        );
    }

    #[test]
    fn wire_cut_prevents_healing_and_stops_useless_smoking() {
        let mut s = base_state();
        s.is_endless = false;
        s.wire_cut_player = true;
        s.max_hp = 4;
        s.player_hp = 1;
        s.dealer_hp = 2;
        s.live = 1;
        s.blank = 1;
        s.player_items.set(ItemKey::Cig, 1);
        s.player_items.set(ItemKey::Med, 1);

        let actions = get_legal_player_actions(&s);
        assert!(
            !actions
                .iter()
                .any(|a| matches!(a.kind, ActionKind::Item { item: ItemKey::Cig | ItemKey::Med })),
            "wire-cut player must not waste own cig or lethal med when dealer cannot steal"
        );
    }

    #[test]
    fn adrenaline_steal_immediate_use_solver_picks_true_optimal_steal() {
        // 已注射肾上腺素：我方1血、庄家2血、剩1发必中实弹、未锯管
        // 庄家有手锯/啤酒/过期药/香烟：必须偷手锯并立即锯管实现 100% 斩杀（偷过期药会立刻50%暴毙，偷啤酒会退掉唯一实弹）
        let mut s = base_state();
        s.player_hp = 1;
        s.dealer_hp = 2;
        s.live = 1;
        s.blank = 0;
        s.dealer_items.set(ItemKey::Saw, 1);
        s.dealer_items.set(ItemKey::Beer, 1);
        s.dealer_items.set(ItemKey::Med, 1);
        s.dealer_items.set(ItemKey::Cig, 1);

        let mut memo = ExactMemo::default();
        let avail = vec![
            "handsaw".to_string(),
            "beer".to_string(),
            "expired medicine".to_string(),
            "cigarettes".to_string(),
        ];
        let res = solve_adrenaline_steal(&s, &avail, DEFAULT_NODE_BUDGET, &mut memo);
        assert_eq!(
            res.ranked[0].action.kind,
            ActionKind::Adrenaline {
                steal: ItemKey::Saw
            }
        );
        approx_eq(res.ranked[0].ev, 1.0, 1e-12);
    }

    #[test]
    fn inverter_raw_pool_decrement_and_mag_resolve() {
        let mut s = base_state();
        s.live = 1;
        s.blank = 2;
        s.is_inverted = true;
        approx_eq(get_true_slot0_live_prob(&s), 2.0 / 3.0, 1e-12);

        let after_live = pop_slot0(&s, true, true);
        assert_eq!(
            (after_live.live, after_live.blank, after_live.is_inverted),
            (1, 1, false)
        );

        let after_blank = pop_slot0(&s, false, true);
        assert_eq!(
            (after_blank.live, after_blank.blank, after_blank.is_inverted),
            (0, 2, false)
        );

        let saw_live = resolve_mag_reveal(&s, TurnOwner::Player, true);
        assert_eq!(
            (
                saw_live.live,
                saw_live.blank,
                saw_live.is_inverted,
                saw_live.known[0]
            ),
            (2, 1, false, 1)
        );
    }

    #[test]
    fn beer_preserves_saw_but_shot_and_reload_reset() {
        let mut s = base_state();
        s.live = 1;
        s.blank = 1;
        s.known = [2, 1, 0, 0, 0, 0, 0, 0];
        s.is_sawed = true;
        s.player_items.set(ItemKey::Beer, 1);

        let beer = get_legal_player_actions(&s)
            .into_iter()
            .find(|a| a.kind == ActionKind::Item { item: ItemKey::Beer })
            .unwrap();
        let after_beer =
            apply_action(&s, &beer, Some(ActionOutcome::Shell { is_live: false })).unwrap();
        assert!(after_beer.is_sawed);
        assert_eq!((after_beer.live, after_beer.blank), (1, 0));

        let after_shot = apply_shot(&s, TurnOwner::Player, TurnOwner::Player, false);
        assert!(!after_shot.is_sawed);

        let mut last = base_state();
        last.live = 0;
        last.blank = 1;
        last.known = [2, 0, 0, 0, 0, 0, 0, 0];
        last.is_sawed = true;
        last.dealer_cuff = 1;
        last.player_cuff = 2;
        last.player_items.set(ItemKey::Beer, 1);
        let last_beer = get_legal_player_actions(&last)
            .into_iter()
            .find(|a| a.kind == ActionKind::Item { item: ItemKey::Beer })
            .unwrap();
        let reloaded =
            apply_action(&last, &last_beer, Some(ActionOutcome::Shell { is_live: false })).unwrap();
        assert_eq!(reloaded.total_shells(), 0);
        assert!(!reloaded.is_sawed);
        assert_eq!((reloaded.dealer_cuff, reloaded.player_cuff), (0, 0));
        assert_eq!(reloaded.turn, TurnOwner::Player);
    }

    #[test]
    fn heuristic_symmetry_and_reload_no_cuff_inheritance() {
        let mut p1 = base_state();
        p1.max_hp = 4;
        p1.player_hp = 1;
        p1.dealer_hp = 2;
        p1.live = 0;
        p1.blank = 0;

        let mut d1 = base_state();
        d1.max_hp = 4;
        d1.player_hp = 2;
        d1.dealer_hp = 1;
        d1.live = 0;
        d1.blank = 0;

        let mut p_mid = p1;
        p_mid.player_hp = 2;
        p_mid.dealer_hp = 3;
        let mut d_mid = d1;
        d_mid.player_hp = 3;
        d_mid.dealer_hp = 2;

        let logit = |v: f64| (v / (1.0 - v)).ln();
        let pen_p = logit(evaluate_heuristic(&p_mid)) - logit(evaluate_heuristic(&p1));
        let bon_d = logit(evaluate_heuristic(&d1)) - logit(evaluate_heuristic(&d_mid));
        approx_eq(pen_p, HEURISTIC_WEIGHTS.one_hp_penalty, 1e-12);
        approx_eq(bon_d, HEURISTIC_WEIGHTS.one_hp_penalty, 1e-12);

        let mut r1 = p1;
        r1.dealer_cuff = 0;
        let mut r2 = p1;
        r2.dealer_cuff = 1;
        r2.is_sawed = true;
        approx_eq(evaluate_heuristic(&r1), evaluate_heuristic(&r2), 1e-12);
    }

    #[test]
    fn acceptance_test_1_inverter_polarity_and_raw_decrement() {
        let mut s = base_state();
        s.max_hp = 4;
        s.player_hp = 1;
        s.dealer_hp = 2;
        s.live = 1;
        s.blank = 1;
        s.player_items.set(ItemKey::Mag, 1);
        s.player_items.set(ItemKey::Saw, 1);
        s.player_items.set(ItemKey::Inv, 1);

        let res = solve(&s);
        let mag = res
            .ranked
            .iter()
            .find(|r| r.action.kind == ActionKind::Item { item: ItemKey::Mag })
            .unwrap();
        let saw = res
            .ranked
            .iter()
            .find(|r| r.action.kind == ActionKind::Item { item: ItemKey::Saw })
            .unwrap();
        let inv = res
            .ranked
            .iter()
            .find(|r| r.action.kind == ActionKind::Item { item: ItemKey::Inv })
            .unwrap();

        assert!(!res.truncated);
        approx_eq(mag.ev, 1.0, 1e-12);
        approx_eq(saw.ev, 1.0, 1e-12);
        approx_eq(res.ranked[0].ev, 1.0, 1e-12);
        approx_eq(res.ranked[1].ev, 1.0, 1e-12);
        assert!(inv.ev > 0.55 && inv.ev < 0.85, "blind inv ev was {}", inv.ev);
    }

    #[test]
    fn acceptance_test_2_beer_keeps_saw_active() {
        let mut s = base_state();
        s.max_hp = 4;
        s.player_hp = 1;
        s.dealer_hp = 2;
        s.live = 1;
        s.blank = 1;
        s.known = [2, 0, 0, 0, 0, 0, 0, 0];
        s.is_sawed = true;
        s.player_items.set(ItemKey::Beer, 1);

        let res = solve(&s);
        let beer = res
            .ranked
            .iter()
            .find(|r| r.action.kind == ActionKind::Item { item: ItemKey::Beer })
            .unwrap();
        let self_shot = res
            .ranked
            .iter()
            .find(|r| {
                r.action.kind
                    == ActionKind::Shoot {
                        target: ShootTarget::SelfTarget,
                    }
            })
            .unwrap();

        assert!(!res.truncated);
        assert_eq!(
            res.ranked[0].action.kind,
            ActionKind::Item {
                item: ItemKey::Beer
            }
        );
        approx_eq(beer.ev, 1.0, 1e-12);
        assert!(self_shot.ev < 0.9, "self_shot ev was {}", self_shot.ev);
    }

    #[test]
    fn acceptance_test_3_full_hp_adrenaline_steal_cig() {
        let mut s = base_state();
        s.max_hp = 3;
        s.player_hp = 3;
        s.dealer_hp = 2;
        s.live = 3;
        s.blank = 0;
        s.player_items.set(ItemKey::Adrenaline, 1);
        s.dealer_items.set(ItemKey::Cig, 1);

        let res = solve(&s);
        let steal_cig = res
            .ranked
            .iter()
            .find(|r| {
                r.action.kind
                    == ActionKind::Adrenaline {
                        steal: ItemKey::Cig,
                    }
            })
            .unwrap();
        let shoot_dealer = res
            .ranked
            .iter()
            .find(|r| {
                r.action.kind
                    == ActionKind::Shoot {
                        target: ShootTarget::Dealer,
                    }
            })
            .unwrap();

        assert!(!res.truncated);
        assert_eq!(
            res.ranked[0].action.kind,
            ActionKind::Adrenaline {
                steal: ItemKey::Cig
            }
        );
        approx_eq(steal_cig.ev, 1.0, 1e-12);
        assert!(shoot_dealer.ev < 1.0);
    }

    #[test]
    fn acceptance_test_4_asymmetric_info_and_dealer_slot0() {
        let mut step_a = base_state();
        step_a.max_hp = 4;
        step_a.player_hp = 1;
        step_a.dealer_hp = 2;
        step_a.live = 2;
        step_a.blank = 1;
        step_a.known = [1, 1, 0, 0, 0, 0, 0, 0];

        let res_a = solve(&step_a);
        let shoot_a = res_a
            .ranked
            .iter()
            .find(|r| {
                r.action.kind
                    == ActionKind::Shoot {
                        target: ShootTarget::Dealer,
                    }
            })
            .unwrap();
        assert!(!res_a.truncated);
        approx_eq(shoot_a.ev, 0.5, 1e-12);

        let mut step_b = step_a;
        step_b.dealer_items.set(ItemKey::Mag, 1);
        let res_b = solve(&step_b);
        let shoot_b = res_b
            .ranked
            .iter()
            .find(|r| {
                r.action.kind
                    == ActionKind::Shoot {
                        target: ShootTarget::Dealer,
                    }
            })
            .unwrap();
        assert!(!res_b.truncated);
        approx_eq(shoot_b.ev, 0.0, 1e-12);
    }

    #[test]
    fn acceptance_test_5_heavy_board_budget_fairness_and_zero_cache_pollution() {
        let mut heavy = base_state();
        heavy.max_hp = 6;
        heavy.player_hp = 4;
        heavy.dealer_hp = 4;
        heavy.live = 4;
        heavy.blank = 4;
        for k in [
            ItemKey::Mag,
            ItemKey::Saw,
            ItemKey::Beer,
            ItemKey::Cuff,
            ItemKey::Cig,
            ItemKey::Inv,
            ItemKey::Adrenaline,
            ItemKey::Phone,
        ] {
            heavy.player_items.set(k, 1);
        }
        for k in [
            ItemKey::Mag,
            ItemKey::Saw,
            ItemKey::Beer,
            ItemKey::Cuff,
            ItemKey::Cig,
            ItemKey::Med,
            ItemKey::Adrenaline,
        ] {
            heavy.dealer_items.set(k, 1);
        }

        let mut shared_memo = ExactMemo::default();
        let res_heavy = solve_with_options(&heavy, DEFAULT_NODE_BUDGET, &mut shared_memo);
        println!(
            "[bench] Test 5 heavy 4L4B 8v7: {:.2}ms, nodes={}, top={} ({:.2}%)",
            res_heavy.ms,
            res_heavy.nodes_visited,
            res_heavy.ranked[0].action.label,
            res_heavy.ranked[0].ev * 100.0
        );

        assert!(res_heavy.truncated);
        assert!(res_heavy.ms < 100.0, "heavy solve took {}ms", res_heavy.ms);
        for r in &res_heavy.ranked {
            assert!(r.nodes_used >= 1);
        }
        assert!(
            !matches!(res_heavy.ranked[0].action.kind, ActionKind::Shoot { .. }),
            "top action should not be blind shoot, got {:?}",
            res_heavy.ranked[0].action
        );

        let mut t1 = base_state();
        t1.max_hp = 4;
        t1.player_hp = 1;
        t1.dealer_hp = 2;
        t1.live = 1;
        t1.blank = 1;
        t1.player_items.set(ItemKey::Mag, 1);
        t1.player_items.set(ItemKey::Saw, 1);
        t1.player_items.set(ItemKey::Inv, 1);
        let res_t1 = solve_with_options(&t1, DEFAULT_NODE_BUDGET, &mut shared_memo);
        assert!(!res_t1.truncated);
        approx_eq(res_t1.ranked[0].ev, 1.0, 1e-12);

        let mut t2 = base_state();
        t2.max_hp = 4;
        t2.player_hp = 1;
        t2.dealer_hp = 2;
        t2.live = 1;
        t2.blank = 1;
        t2.known = [2, 0, 0, 0, 0, 0, 0, 0];
        t2.is_sawed = true;
        t2.player_items.set(ItemKey::Beer, 1);
        let res_t2 = solve_with_options(&t2, DEFAULT_NODE_BUDGET, &mut shared_memo);
        assert!(!res_t2.truncated);
        assert_eq!(
            res_t2.ranked[0].action.kind,
            ActionKind::Item {
                item: ItemKey::Beer
            }
        );
        approx_eq(res_t2.ranked[0].ev, 1.0, 1e-12);
    }

    #[test]
    fn combo_peeks_with_stolen_mag_before_sawing_or_inverting() {
        // 场景 A：精确 100% 斩杀局（我方有手锯+逆转器+肾上腺素，庄家有放大镜）
        // 必须先肾上腺素偷放大镜看弹，绝不先手锯或先盲逆转
        let mut s_exact = base_state();
        s_exact.max_hp = 4;
        s_exact.player_hp = 2;
        s_exact.dealer_hp = 2;
        s_exact.live = 1;
        s_exact.blank = 2;
        s_exact.player_items.set(ItemKey::Saw, 1);
        s_exact.player_items.set(ItemKey::Inv, 1);
        s_exact.player_items.set(ItemKey::Adrenaline, 1);
        s_exact.dealer_items.set(ItemKey::Mag, 1);

        let res_exact = solve(&s_exact);
        assert!(!res_exact.truncated);
        assert_eq!(
            res_exact.ranked[0].action.kind,
            ActionKind::Adrenaline {
                steal: ItemKey::Mag
            },
            "Exact combo must steal Mag BEFORE Saw/Inv, got {:?}",
            res_exact.ranked[0].action
        );
        approx_eq(res_exact.ranked[0].ev, 1.0, 1e-12);

        // 哪怕已经锯了枪管，也必须先偷放大镜，绝不盲用逆转器
        let mut s_sawed = s_exact;
        s_sawed.player_items.set(ItemKey::Saw, 0);
        s_sawed.is_sawed = true;
        let res_sawed = solve(&s_sawed);
        assert!(!res_sawed.truncated);
        assert_eq!(
            res_sawed.ranked[0].action.kind,
            ActionKind::Adrenaline {
                steal: ItemKey::Mag
            },
            "Sawed state must still steal Mag BEFORE blind Inv, got {:?}",
            res_sawed.ranked[0].action
        );
        let blind_inv = res_sawed
            .ranked
            .iter()
            .find(|r| r.action.kind == ActionKind::Item { item: ItemKey::Inv })
            .unwrap();
        assert!(
            res_sawed.ranked[0].ev > blind_inv.ev + 0.10,
            "Steal Mag ({:.3}) must crush blind Inv ({:.3})",
            res_sawed.ranked[0].ev,
            blind_inv.ev
        );

        // 场景 B：重型截断空弹偏多盘面（2L 4B，6血，满桌道具，模拟实机出现过“手锯->逆转->偷放大镜”的局面）
        let mut heavy_combo = base_state();
        heavy_combo.max_hp = 6;
        heavy_combo.player_hp = 4;
        heavy_combo.dealer_hp = 4;
        heavy_combo.live = 2;
        heavy_combo.blank = 4;
        for k in [
            ItemKey::Saw,
            ItemKey::Inv,
            ItemKey::Adrenaline,
            ItemKey::Cuff,
            ItemKey::Cig,
            ItemKey::Beer,
            ItemKey::Phone,
        ] {
            heavy_combo.player_items.set(k, 1);
        }
        for k in [
            ItemKey::Mag,
            ItemKey::Saw,
            ItemKey::Cuff,
            ItemKey::Cig,
            ItemKey::Beer,
            ItemKey::Med,
        ] {
            heavy_combo.dealer_items.set(k, 1);
        }

        let mut memo = ExactMemo::default();
        let res_heavy = solve_deep_parallel(&heavy_combo, 150, &mut memo);
        println!(
            "[combo] Heavy 2L4B D{} ({:.1}ms):",
            res_heavy.depth_reached, res_heavy.ms,
        );
        for (i, r) in res_heavy.ranked.iter().take(8).enumerate() {
            println!("  #{} {:<16} {:.2}%", i + 1, r.action.label, r.ev * 100.0);
        }
        assert!(
            !matches!(
                res_heavy.ranked[0].action.kind,
                ActionKind::Item {
                    item: ItemKey::Saw | ItemKey::Inv
                }
            ),
            "Heavy blank-rich board must not blindly Saw or Inv first, got {:?}",
            res_heavy.ranked[0].action
        );

        // 重型盘面已锯管状态下，也绝不能在庄家有放大镜时盲用逆转器
        let mut heavy_sawed = heavy_combo;
        heavy_sawed.player_items.set(ItemKey::Saw, 0);
        heavy_sawed.is_sawed = true;
        let mut memo2 = ExactMemo::default();
        let res_heavy_sawed = solve_deep_parallel(&heavy_sawed, 150, &mut memo2);
        println!(
            "[combo] Heavy-Sawed 2L4B D{} ({:.1}ms):",
            res_heavy_sawed.depth_reached, res_heavy_sawed.ms,
        );
        for (i, r) in res_heavy_sawed.ranked.iter().take(8).enumerate() {
            println!("  #{} {:<16} {:.2}%", i + 1, r.action.label, r.ev * 100.0);
        }
        assert_ne!(
            res_heavy_sawed.ranked[0].action.kind,
            ActionKind::Item { item: ItemKey::Inv },
            "Heavy sawed board must NOT blind-invert before stealing dealer's Mag, got {:?}",
            res_heavy_sawed.ranked[0].action
        );

        // 场景 C：纯手锯+逆转器+肾上腺素 对阵 庄家放大镜（多种实空比例 & 精确/截断混合）
        // 无论满桌还是残局，只要庄家有放大镜且没有更高价值偷取目标，绝不能先盲锯或盲逆转
        for (name, live, blank, p_hp, d_hp, extra_items) in [
            ("1L3B pure", 1u8, 3u8, 4u8, 4u8, false),
            ("2L4B pure", 2, 4, 4, 4, false),
            ("2L3B pure", 2, 3, 4, 4, false),
            ("2L4B crowded", 2, 4, 5, 5, true),
            ("3L4B crowded", 3, 4, 5, 5, true),
        ] {
            let mut st = base_state();
            st.max_hp = 5;
            st.player_hp = p_hp;
            st.dealer_hp = d_hp;
            st.live = live;
            st.blank = blank;
            st.player_items.set(ItemKey::Saw, 1);
            st.player_items.set(ItemKey::Inv, 1);
            st.player_items.set(ItemKey::Adrenaline, 1);
            st.dealer_items.set(ItemKey::Mag, 1);
            if extra_items {
                st.player_items.set(ItemKey::Cuff, 1);
                st.player_items.set(ItemKey::Beer, 1);
                st.player_items.set(ItemKey::Phone, 1);
                st.dealer_items.set(ItemKey::Beer, 1);
                st.dealer_items.set(ItemKey::Phone, 1);
                st.dealer_items.set(ItemKey::Inv, 1);
            }
            let mut m = ExactMemo::default();
            let r = solve_deep_parallel(&st, 150, &mut m);
            println!(
                "[combo-chain] {name:<13} D{:>2} trunc={:<5} ({:>5.1}ms): #1={} ({:.2}%), #2={} ({:.2}%), #3={} ({:.2}%)",
                r.depth_reached,
                r.truncated,
                r.ms,
                r.ranked[0].action.label,
                r.ranked[0].ev * 100.0,
                r.ranked[1].action.label,
                r.ranked[1].ev * 100.0,
                r.ranked[2].action.label,
                r.ranked[2].ev * 100.0,
            );
            assert!(
                !matches!(
                    r.ranked[0].action.kind,
                    ActionKind::Item {
                        item: ItemKey::Saw | ItemKey::Inv
                    }
                ),
                "{name}: must not blindly Saw or Inv when dealer has Mag! top={:?}",
                r.ranked[0].action
            );

            // 再测已锯管状态：绝不能先盲逆转再偷放大镜
            let mut st_saw = st;
            st_saw.player_items.set(ItemKey::Saw, 0);
            st_saw.is_sawed = true;
            let mut m2 = ExactMemo::default();
            let r2 = solve_deep_parallel(&st_saw, 150, &mut m2);
            println!(
                "  -> after Saw D{:>2} trunc={:<5} ({:>5.1}ms): #1={} ({:.2}%), #2={} ({:.2}%)",
                r2.depth_reached,
                r2.truncated,
                r2.ms,
                r2.ranked[0].action.label,
                r2.ranked[0].ev * 100.0,
                r2.ranked[1].action.label,
                r2.ranked[1].ev * 100.0,
            );
            assert_ne!(
                r2.ranked[0].action.kind,
                ActionKind::Item { item: ItemKey::Inv },
                "{name} after Saw: must NOT blind-invert before stealing Mag! top={:?}",
                r2.ranked[0].action
            );
        }
    }

    #[test]
    fn bench_cpu_hard_boards() {
        // Board A: 满桌 4L 4B 8v7 道具 (Test 5)
        let mut board_a = base_state();
        board_a.max_hp = 6;
        board_a.player_hp = 4;
        board_a.dealer_hp = 4;
        board_a.live = 4;
        board_a.blank = 4;
        for k in [
            ItemKey::Mag,
            ItemKey::Saw,
            ItemKey::Beer,
            ItemKey::Cuff,
            ItemKey::Cig,
            ItemKey::Inv,
            ItemKey::Adrenaline,
            ItemKey::Phone,
        ] {
            board_a.player_items.set(k, 1);
        }
        for k in [
            ItemKey::Mag,
            ItemKey::Saw,
            ItemKey::Beer,
            ItemKey::Cuff,
            ItemKey::Cig,
            ItemKey::Med,
            ItemKey::Adrenaline,
        ] {
            board_a.dealer_items.set(k, 1);
        }

        // Board B: 深连招残局 (2L 2B 未知, 我方1血 vs 庄家4血, 6道具 vs 3道具)
        let mut board_b = base_state();
        board_b.max_hp = 4;
        board_b.player_hp = 1;
        board_b.dealer_hp = 4;
        board_b.live = 2;
        board_b.blank = 2;
        for k in [
            ItemKey::Mag,
            ItemKey::Saw,
            ItemKey::Inv,
            ItemKey::Cuff,
            ItemKey::Beer,
            ItemKey::Cig,
        ] {
            board_b.player_items.set(k, 1);
        }
        for k in [ItemKey::Mag, ItemKey::Saw, ItemKey::Cig] {
            board_b.dealer_items.set(k, 1);
        }

        // Board C: 中后期 3L 3B, 6v5 道具
        let mut board_c = base_state();
        board_c.max_hp = 4;
        board_c.player_hp = 3;
        board_c.dealer_hp = 3;
        board_c.live = 3;
        board_c.blank = 3;
        for k in [
            ItemKey::Mag,
            ItemKey::Saw,
            ItemKey::Cuff,
            ItemKey::Inv,
            ItemKey::Beer,
            ItemKey::Adrenaline,
        ] {
            board_c.player_items.set(k, 1);
        }
        for k in [
            ItemKey::Mag,
            ItemKey::Saw,
            ItemKey::Cuff,
            ItemKey::Cig,
            ItemKey::Adrenaline,
        ] {
            board_c.dealer_items.set(k, 1);
        }

        for (name, st) in [
            ("Board A (4L4B 8v7)", board_a),
            ("Board B (2L2B 6v3 深连招)", board_b),
            ("Board C (3L3B 6v5)", board_c),
        ] {
            for budget in [40_000usize, 500_000usize] {
                let mut memo = ExactMemo::default();
                let res = solve_with_options(&st, budget, &mut memo);
                let nps = if res.ms > 0.0 {
                    (res.nodes_visited as f64 / (res.ms / 1000.0)) / 1_000_000.0
                } else {
                    0.0
                };
                println!(
                    "[1T-OPT  ] {name} | budget={budget:>7} | D{:>2} | {:>6.2}ms | nodes={:>7} ({:.2}M/s) | trunc={} | #1={} ({:.2}%)",
                    res.depth_reached,
                    res.ms,
                    res.nodes_visited,
                    nps,
                    res.truncated,
                    res.ranked[0].action.label,
                    res.ranked[0].ev * 100.0
                );
            }

            for think_ms in [150u64, 350u64] {
                let mut memo = ExactMemo::default();
                let res = solve_deep_parallel(&st, think_ms, &mut memo);
                let nps = if res.ms > 0.0 {
                    (res.nodes_visited as f64 / (res.ms / 1000.0)) / 1_000_000.0
                } else {
                    0.0
                };
                println!(
                    "[MT-{:>3}ms] {name} | {:>2} threads | D{:>2} | {:>6.2}ms | nodes={:>9} ({:>5.2}M/s) | trunc={} | #1={} ({:.2}%)",
                    think_ms,
                    res.threads_used,
                    res.depth_reached,
                    res.ms,
                    res.nodes_visited,
                    nps,
                    res.truncated,
                    res.ranked[0].action.label,
                    res.ranked[0].ev * 100.0
                );
            }
        }

        // 验证多核深搜后复用 shared_memo 切回测试题 1，依然零污染且 100% 精确
        let mut shared_memo = ExactMemo::default();
        let _ = solve_deep_parallel(&board_a, 150, &mut shared_memo);
        let mut t1 = base_state();
        t1.max_hp = 4;
        t1.player_hp = 1;
        t1.dealer_hp = 2;
        t1.live = 1;
        t1.blank = 1;
        t1.player_items.set(ItemKey::Mag, 1);
        t1.player_items.set(ItemKey::Saw, 1);
        t1.player_items.set(ItemKey::Inv, 1);
        let res_t1 = solve_deep_parallel(&t1, 150, &mut shared_memo);
        assert!(!res_t1.truncated);
        approx_eq(res_t1.ranked[0].ev, 1.0, 1e-12);
    }
}
