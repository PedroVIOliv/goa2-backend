//! O contexto de execução (`state.execution_context` do Python): o que os passos de uma ação
//! deixam uns para os outros. Vale do começo ao fim do turno de um herói.
//!
//! As chaves são um enum. Uma chave nova (de um passo do motor ou de uma carta) é uma linha em
//! `keys!`, com o nome do Python ao lado.

use crate::data::Action;
use crate::domain::board::Hex;
use crate::domain::state::{CardId, EntityId};

/// Monta o enum `Key` e o nome que cada chave tem no Python.
macro_rules! keys {
    ($($(#[$doc:meta])* $name:ident = $py:literal,)*) => {
        /// Uma chave do contexto de execução. Sem `repr` fixo: cabe num byte até 256 chaves e o
        /// compilador passa a dois quando os heróis trouxerem mais (o par `(Key, Val)` do `Ctx`
        /// tem o mesmo tamanho nos dois casos).
        #[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
        pub enum Key {
            $($(#[$doc])* $name,)*
        }

        impl Key {
            /// O nome da chave no Python (para mensagens e documentação).
            pub const fn as_str(self) -> &'static str {
                match self {
                    $(Key::$name => $py,)*
                }
            }
        }
    };
}

keys! {
    // Ataque e defesa (`steps/combat.py`, `steps/reactions.py`).
    AttackerId = "attacker_id",
    AttackDamage = "attack_damage",
    AttackIsRanged = "attack_is_ranged",
    AttackIsBasic = "attack_is_basic",
    AttackCardId = "attack_card_id",
    AttackEffectId = "attack_effect_id",
    VictimId = "victim_id",
    DefenderId = "defender_id",
    DefenseValue = "defense_value",
    DefenseCardId = "defense_card_id",
    DefenseCardColor = "defense_card_color",
    DefenseBonus = "defense_bonus",
    DefenseInvalid = "defense_invalid",
    DefenseUsesInitiative = "defense_uses_initiative",
    IsPrimaryDefense = "is_primary_defense",
    BlockPrimaryDefense = "block_primary_defense",
    BlockSucceeded = "block_succeeded",
    AutoBlock = "auto_block",
    IgnoreMinionDefense = "ignore_minion_defense",
    MinionDefenseModifier = "minion_defense_modifier",
    SnorriUltRuneDefense = "snorri_ult_rune_defense",
    LastCombatTarget = "last_combat_target",
    LastDefeatedMinionId = "last_defeated_minion_id",
    DefeatLog = "defeat_log",
    DefeatMarks = "defeat_marks",
    /// Onde o `SetActorStep` guarda quem agia antes da defesa.
    PrePamActor = "_pre_pam_actor",
    DiscardPam = "_discard_pam",
    PreDefenseActor = "_pre_defense_actor",
    PreOnblockActor = "_pre_onblock_actor",
    Discard = "_discard",

    // A ação em curso (`steps/cards.py`, `steps/utility.py`).
    CurrentActionType = "current_action_type",
    CurrentCardId = "current_card_id",
    ActionTypeStack = "action_type_stack",
    ActionContextStack = "action_context_stack",
    PerformingCardId = "performing_card_id",
    RepeatedAction = "repeated_action",
    BasicActionType = "basic_action_type",
    BasicActionValue = "basic_action_value",
    BasicActionRange = "basic_action_range",
    BasicActionEffectId = "basic_action_effect_id",
    BasicActionCardId = "basic_action_card_id",
    BasicActionMoveRestrictions = "basic_action_move_restrictions",

    // Movimento, descarte, limpar, renascer.
    TargetHex = "target_hex",
    PushVictimId = "push_victim_id",
    CardToDiscard = "card_to_discard",
    DiscardSource = "discard_source",
    DiscardedCardId = "discarded_card_id",
    DiscardedCardOwnerId = "discarded_card_owner_id",
    ClearTargets = "clear_targets",
    SkippedRespawn = "skipped_respawn",

    // Desfazer (`engine/session.py`).
    RollbackFrozen = "rollback_frozen",
    RollbackReanchorPending = "rollback_reanchor_pending",

    /// `CountMatchFilter.ORIGIN_HEX_KEY`: a casa do candidato, para os sub-filtros medirem a
    /// partir dela. No Rust a chave nunca entra no contexto: só marca o `RangeFilter`.
    CmfOriginHex = "_cmf_origin_hex",

    // Chaves escolhidas pelas cartas (`src/effects/`), por herói.
    // Arien
    VictimId1 = "victim_id_1",
    VictimId2 = "victim_id_2",
    BackstabVictimId = "backstab_victim_id",
    BackstabVictimId1 = "backstab_victim_id_1",
    BackstabVictimId2 = "backstab_victim_id_2",
    NudgeUnitId = "nudge_unit_id",
    NudgeDest = "nudge_dest",
    SwapTargetId = "swap_target_id",
    SwapTarget1 = "swap_target_1",
    SwapTarget2 = "swap_target_2",
    CanRepeat = "can_repeat",
    PushTargetId = "push_target_id",
    PushDistance = "push_distance",
    // Brogan
    SelectedHex = "selected_hex",
    VictimHex = "victim_hex",
    BashVictim = "bash_victim",
    CounterVictim = "counter_victim",
    DashDestination = "dash_destination",
    RushDestination = "rush_destination",
    ChargeDestination = "charge_destination",
    AttackChoice = "attack_choice",
    ChoseMelee = "chose_melee",
    ChoseRanged = "chose_ranged",
    MeleeVictimId = "melee_victim_id",
    /// Com o erro de grafia do Python (Throwing Axe): é outra chave, não a de cima.
    MeeleeVictimId = "meelee_victim_id",
    DiscardForRange = "discard_for_range",
    DiscardCount = "discard_count",
    HasDiscard = "has_discard",
    CoinTarget = "coin_target",
    HeroDied = "hero_died",
    RetrievedCard = "retrieved_card",
    // Rowenna
    RetrieveAlly = "retrieve_ally",
    AllyRetrievedCard = "ally_retrieved_card",
    SwapTarget = "swap_target",
    DefeatTarget = "defeat_target",
    ActorDiscardCount = "actor_discard_count",
    ActorDiscardEmpty = "actor_discard_empty",
    DiscardVictim = "discard_victim",
    AdjEnemyHeroCount = "adj_enemy_hero_count",
    HasAdjEnemyHero = "has_adj_enemy_hero",
    MeleeChoice = "melee_choice",
    ChosePlaceFriendly = "chose_place_friendly",
    TargetEnemyHero = "target_enemy_hero",
    PlaceMinion1 = "place_minion_1",
    PlaceDest1 = "place_dest_1",
    ChosePlaceEnemy = "chose_place_enemy",
    PlaceMinion2 = "place_minion_2",
    PlaceDest2 = "place_dest_2",
    MeleeChoiceA = "melee_choice_a",
    ChoseFriendlyA = "chose_friendly_a",
    TargetHeroA = "target_hero_a",
    PlaceMinA = "place_min_a",
    PlaceDestA = "place_dest_a",
    ChoseEnemyA = "chose_enemy_a",
    PlaceEminA = "place_emin_a",
    PlaceEdestA = "place_edest_a",
    MeleeChoiceB = "melee_choice_b",
    ChoseFriendlyB = "chose_friendly_b",
    TargetHeroB = "target_hero_b",
    PlaceMinB = "place_min_b",
    PlaceDestB = "place_dest_b",
    ChoseEnemyB = "chose_enemy_b",
    PlaceEminB = "place_emin_b",
    PlaceEdestB = "place_edest_b",
    TargetIsHero = "target_is_hero",
    TargetRetrievedCard = "target_retrieved_card",
    ActorRetrievedCard = "actor_retrieved_card",
    TargetHero = "target_hero",
    GauntletDest = "gauntlet_dest",
    EnemyMoveDest = "enemy_move_dest",
    RowennaId = "rowenna_id",
    // Misa (e o `ResolvePreActionMovementStep`, que só ela usa)
    PreActionMoveHex = "pre_action_move_hex",
    PsCanPush = "ps_can_push",
    PsPushDest = "ps_push_dest",
    TsCanPush = "ts_can_push",
    TsPushDest = "ts_push_dest",
    MoveOrigin = "move_origin",
    MoveDest = "move_dest",
    CrossedEnemy = "crossed_enemy",
    PlaceDest = "place_dest",
    SwapA = "swap_a",
    SwapB = "swap_b",
    SwoopDest = "swoop_dest",
    SwoopRetrieved = "swoop_retrieved",
    SwoopUltAdjVictim = "swoop_ult_adj_victim",
    SoarChoice = "soar_choice",
    ChosePlace = "chose_place",
    ChoseDefeat = "chose_defeat",
    SoarDest = "soar_dest",
    SoarDefeatTarget = "soar_defeat_target",
    SoarUltAAdjVictim = "soar_ult_a_adj_victim",
    SoarUltDefeatTarget = "soar_ult_defeat_target",
    SoarUltDest = "soar_ult_dest",
    SoarUltBAdjVictim = "soar_ult_b_adj_victim",
    // Brynn
    BrynnMoveDest = "brynn_move_dest",
    MgUnit1 = "mg_unit1",
    MgDest1 = "mg_dest1",
    MgEnemyCount = "mg_enemy_count",
    MgHasEnemy = "mg_has_enemy",
    MgUnit2 = "mg_unit2",
    MgDest2 = "mg_dest2",
    TrapChoice = "trap_choice",
    TrapA = "trap_a",
    TrapB = "trap_b",
    TrapVictim = "trap_victim",
    TgEnemyCount = "tg_enemy_count",
    TgHasEnemy = "tg_has_enemy",
    TgMoveDest = "tg_move_dest",
    /// Sem o `_id`: é outra chave que `VictimId`.
    Victim = "victim",
    HaQualifies = "ha_qualifies",
    HaBonus = "ha_bonus",
    PpCard = "pp_card",
    PpChoice = "pp_choice",
    PpDo = "pp_do",
    SplitQualifies = "split_qualifies",
    Victim2 = "victim2",
    DecoyUnit1 = "decoy_unit1",
    DecoyDest1 = "decoy_dest1",
    DecoyUnit2 = "decoy_unit2",
    DecoyDest2 = "decoy_dest2",
    FgChoice = "fg_choice",
    FgA = "fg_a",
    FgB = "fg_b",
    FgVictim = "fg_victim",
    // Sabina
    TargetStillAdjacent = "target_still_adjacent",
    WasAdjacent = "was_adjacent",
    RemoveTarget = "remove_target",
    RemoveTargets = "remove_targets",
    CurrentRemoveTarget = "current_remove_target",
    TmMinion = "tm_minion",
    TmDest = "tm_dest",
    TmRMinion = "tm_r_minion",
    TmRDest = "tm_r_dest",
    MoMinion = "mo_minion",
    MoDest = "mo_dest",
    MoRMinion = "mo_r_minion",
    MoRDest = "mo_r_dest",
    PtvMinion = "ptv_minion",
    PtvDest = "ptv_dest",
    PtvRMinion = "ptv_r_minion",
    PtvRDest = "ptv_r_dest",
    FriendlyMinionCount = "friendly_minion_count",
    CanRetrieve = "can_retrieve",
    PlayedAttackCount = "played_attack_count",
    TargetPlayedAttack = "target_played_attack",
    AtkBonus = "atk_bonus",
    SupportVictim = "support_victim",
    // Wasp
    ShockVictim = "shock_victim",
    ElectrocuteVictim = "electrocute_victim",
    ElectroblastVictim = "electroblast_victim",
    TelekinesisTarget = "telekinesis_target",
    TelekinesisDest = "telekinesis_dest",
    ThunderTarget1 = "thunder_target_1",
    ThunderTarget2 = "thunder_target_2",
    CanRepeatThunder = "can_repeat_thunder",
    ReflectVictim = "reflect_victim",
    DeflectVictim = "deflect_victim",
    LiftTarget = "lift_target",
    LiftDest = "lift_dest",
    PushTargets = "push_targets",
    CurrentPushTarget = "current_push_target",
    PushCollision = "push_collision",
    IsHero = "is_hero",
    ShouldDiscard = "should_discard",
    HvMinion = "hv_minion",
    HvHero = "hv_hero",
    // Wuk
    ThrowTarget = "throw_target",
    ThrowDest = "throw_dest",
    CanopyChoice = "canopy_choice",
    CanopySelf = "canopy_self",
    CanopyTreeSelf = "canopy_tree_self",
    CanopyAlly = "canopy_ally",
    CanopyAllyUnit = "canopy_ally_unit",
    CanopyTreeAlly = "canopy_tree_ally",
    RetrieveTree = "retrieve_tree",
    SelfRetrieveCard = "self_retrieve_card",
    FriendlyRetrieveAlly = "friendly_retrieve_ally",
    FriendlyRetrieveCard = "friendly_retrieve_card",
    RetrieveChoice = "retrieve_choice",
    RetrieveSelf = "retrieve_self",
    RetrieveFriendly = "retrieve_friendly",
    NwChoice = "nw_choice",
    NwMode1 = "nw_mode1",
    NwMode2 = "nw_mode2",
    NwTarget1 = "nw_target1",
    NwTarget2 = "nw_target2",
    ChampOrder = "champ_order",
    ChampHeroFirst = "champ_hero_first",
    ChampTreeFirst = "champ_tree_first",
    ChampH1 = "champ_h1",
    ChampH2 = "champ_h2",
    ChampT2 = "champ_t2",
    ChampT1 = "champ_t1",
    SaplingHex0 = "sapling_hex_0",
    SaplingHex1 = "sapling_hex_1",
    SaplingHex2 = "sapling_hex_2",
    SlamChoice = "slam_choice",
    SlamMode1 = "slam_mode1",
    SlamMinion = "slam_minion",
    SlamMode2 = "slam_mode2",
    SlamTree = "slam_tree",
    SlamTarget = "slam_target",
    MarchTreeHex = "march_tree_hex",
    TrampleMode = "trample_mode",
    ChoseNormalMovement = "chose_normal_movement",
    ChoseTrample = "chose_trample",
    TrampleHeroes = "trample_heroes",
    TrampleHero = "trample_hero",
    TrampleMinion0 = "trample_minion_0",
    TrampleMinion1 = "trample_minion_1",
    // Xargatha
    AdjAtkBonus = "adj_atk_bonus",
    AdjRngBonus = "adj_rng_bonus",
    SirensCallTarget = "sirens_call_target",
    SirensCallDest = "sirens_call_dest",
    CharmedMinion = "charmed_minion",
    CharmDest = "charm_dest",
    CharmedMinionAfter = "charmed_minion_after",
    CharmDestAfter = "charm_dest_after",
    FinalEmbraceVictim = "final_embrace_victim",
    ConstrictVictim = "constrict_victim",
    AdjacentEnemyCount = "adjacent_enemy_count",
    HasAdjacentEnemy = "has_adjacent_enemy",
    AdjacentMinionCount = "adjacent_minion_count",
    HasAdjacentMinion = "has_adjacent_minion",
    // Garrus
    ChargeChoice = "charge_choice",
    ChoseCharge = "chose_charge",
    ChoseStandard = "chose_standard",
    ChargeDiscardCount = "charge_discard_count",
    ChargeHasDiscard = "charge_has_discard",
    ChargeMoveDest = "charge_move_dest",
    DashDest = "dash_dest",
    DashPushTarget = "dash_push_target",
    PullTarget = "pull_target",
    PullDest = "pull_dest",
    PushTarget = "push_target",
    PushDest = "push_dest",
    EnemyHeroCount = "enemy_hero_count",
    RetrieveCard0 = "retrieve_card_0",
    RetrieveCard1 = "retrieve_card_1",
    PilumVictim = "pilum_victim",
    PilumMoveDest = "pilum_move_dest",
    AngryDiscardCount = "angry_discard_count",
    HowlDiscardCard = "howl_discard_card",
    // Mortimer (uma escolha por volta; as voltas de cada carta têm chaves próprias)
    StageDiveHero = "stage_dive_hero",
    StageDiveZombie = "stage_dive_zombie",
    StageDiveZombieDest = "stage_dive_zombie_dest",
    StageDiveSwapZombie = "stage_dive_swap_zombie",
    StageDiveChoice = "stage_dive_choice",
    StageDiveChoseMove = "stage_dive_chose_move",
    StageDiveChoseSwap = "stage_dive_chose_swap",
    MortimerCrowd0Hero = "mortimer_crowd_0_hero",
    MortimerCrowd0Zombie = "mortimer_crowd_0_zombie",
    MortimerCrowd0ZombieDest = "mortimer_crowd_0_zombie_dest",
    MortimerCrowd0SwapZombie = "mortimer_crowd_0_swap_zombie",
    MortimerCrowd0Choice = "mortimer_crowd_0_choice",
    MortimerCrowd0ChoseMove = "mortimer_crowd_0_chose_move",
    MortimerCrowd0ChoseSwap = "mortimer_crowd_0_chose_swap",
    MortimerCrowd1Hero = "mortimer_crowd_1_hero",
    MortimerCrowd1Zombie = "mortimer_crowd_1_zombie",
    MortimerCrowd1ZombieDest = "mortimer_crowd_1_zombie_dest",
    MortimerCrowd1SwapZombie = "mortimer_crowd_1_swap_zombie",
    MortimerCrowd1Choice = "mortimer_crowd_1_choice",
    MortimerCrowd1ChoseMove = "mortimer_crowd_1_chose_move",
    MortimerCrowd1ChoseSwap = "mortimer_crowd_1_chose_swap",
    MortimerCrowd2Hero = "mortimer_crowd_2_hero",
    MortimerCrowd2Zombie = "mortimer_crowd_2_zombie",
    MortimerCrowd2ZombieDest = "mortimer_crowd_2_zombie_dest",
    MortimerCrowd2SwapZombie = "mortimer_crowd_2_swap_zombie",
    MortimerCrowd2Choice = "mortimer_crowd_2_choice",
    MortimerCrowd2ChoseMove = "mortimer_crowd_2_chose_move",
    MortimerCrowd2ChoseSwap = "mortimer_crowd_2_chose_swap",
    MortimerCrowd3Hero = "mortimer_crowd_3_hero",
    MortimerCrowd3Zombie = "mortimer_crowd_3_zombie",
    MortimerCrowd3ZombieDest = "mortimer_crowd_3_zombie_dest",
    MortimerCrowd3SwapZombie = "mortimer_crowd_3_swap_zombie",
    MortimerCrowd3Choice = "mortimer_crowd_3_choice",
    MortimerCrowd3ChoseMove = "mortimer_crowd_3_chose_move",
    MortimerCrowd3ChoseSwap = "mortimer_crowd_3_chose_swap",
    MortimerCrowd4Hero = "mortimer_crowd_4_hero",
    MortimerCrowd4Zombie = "mortimer_crowd_4_zombie",
    MortimerCrowd4ZombieDest = "mortimer_crowd_4_zombie_dest",
    MortimerCrowd4SwapZombie = "mortimer_crowd_4_swap_zombie",
    MortimerCrowd4Choice = "mortimer_crowd_4_choice",
    MortimerCrowd4ChoseMove = "mortimer_crowd_4_chose_move",
    MortimerCrowd4ChoseSwap = "mortimer_crowd_4_chose_swap",
    MortimerHorde0Zombie = "mortimer_horde_0_zombie",
    MortimerHorde0ZombieDest = "mortimer_horde_0_zombie_dest",
    MortimerHorde0ReplaceMinion = "mortimer_horde_0_replace_minion",
    MortimerHorde0ReplaceHex = "mortimer_horde_0_replace_hex",
    MortimerHorde0Choice = "mortimer_horde_0_choice",
    MortimerHorde0ChoseMove = "mortimer_horde_0_chose_move",
    MortimerHorde0ChoseReplace = "mortimer_horde_0_chose_replace",
    MortimerHorde1Zombie = "mortimer_horde_1_zombie",
    MortimerHorde1ZombieDest = "mortimer_horde_1_zombie_dest",
    MortimerHorde1ReplaceMinion = "mortimer_horde_1_replace_minion",
    MortimerHorde1ReplaceHex = "mortimer_horde_1_replace_hex",
    MortimerHorde1Choice = "mortimer_horde_1_choice",
    MortimerHorde1ChoseMove = "mortimer_horde_1_chose_move",
    MortimerHorde1ChoseReplace = "mortimer_horde_1_chose_replace",
    MortimerHorde2Zombie = "mortimer_horde_2_zombie",
    MortimerHorde2ZombieDest = "mortimer_horde_2_zombie_dest",
    MortimerHorde2ReplaceMinion = "mortimer_horde_2_replace_minion",
    MortimerHorde2ReplaceHex = "mortimer_horde_2_replace_hex",
    MortimerHorde2Choice = "mortimer_horde_2_choice",
    MortimerHorde2ChoseMove = "mortimer_horde_2_chose_move",
    MortimerHorde2ChoseReplace = "mortimer_horde_2_chose_replace",
    MortimerHorde3Zombie = "mortimer_horde_3_zombie",
    MortimerHorde3ZombieDest = "mortimer_horde_3_zombie_dest",
    MortimerHorde3ReplaceMinion = "mortimer_horde_3_replace_minion",
    MortimerHorde3ReplaceHex = "mortimer_horde_3_replace_hex",
    MortimerHorde3Choice = "mortimer_horde_3_choice",
    MortimerHorde3ChoseMove = "mortimer_horde_3_chose_move",
    MortimerHorde3ChoseReplace = "mortimer_horde_3_chose_replace",
    MortimerHorde4Zombie = "mortimer_horde_4_zombie",
    MortimerHorde4ZombieDest = "mortimer_horde_4_zombie_dest",
    MortimerHorde4ReplaceMinion = "mortimer_horde_4_replace_minion",
    MortimerHorde4ReplaceHex = "mortimer_horde_4_replace_hex",
    MortimerHorde4Choice = "mortimer_horde_4_choice",
    MortimerHorde4ChoseMove = "mortimer_horde_4_chose_move",
    MortimerHorde4ChoseReplace = "mortimer_horde_4_chose_replace",
    MortimerKnife0Zombie = "mortimer_knife_0_zombie",
    MortimerKnife0ZombieDest = "mortimer_knife_0_zombie_dest",
    MortimerKnife0RemoveZombie = "mortimer_knife_0_remove_zombie",
    MortimerKnife0Choice = "mortimer_knife_0_choice",
    MortimerKnife0ChoseMove = "mortimer_knife_0_chose_move",
    MortimerKnife0ChoseRemove = "mortimer_knife_0_chose_remove",
    MortimerKnife1Zombie = "mortimer_knife_1_zombie",
    MortimerKnife1ZombieDest = "mortimer_knife_1_zombie_dest",
    MortimerKnife1RemoveZombie = "mortimer_knife_1_remove_zombie",
    MortimerKnife1Choice = "mortimer_knife_1_choice",
    MortimerKnife1ChoseMove = "mortimer_knife_1_chose_move",
    MortimerKnife1ChoseRemove = "mortimer_knife_1_chose_remove",
    MortimerKnife2Zombie = "mortimer_knife_2_zombie",
    MortimerKnife2ZombieDest = "mortimer_knife_2_zombie_dest",
    MortimerKnife2RemoveZombie = "mortimer_knife_2_remove_zombie",
    MortimerKnife2Choice = "mortimer_knife_2_choice",
    MortimerKnife2ChoseMove = "mortimer_knife_2_chose_move",
    MortimerKnife2ChoseRemove = "mortimer_knife_2_chose_remove",
    MortimerKnife3Zombie = "mortimer_knife_3_zombie",
    MortimerKnife3ZombieDest = "mortimer_knife_3_zombie_dest",
    MortimerKnife3RemoveZombie = "mortimer_knife_3_remove_zombie",
    MortimerKnife3Choice = "mortimer_knife_3_choice",
    MortimerKnife3ChoseMove = "mortimer_knife_3_chose_move",
    MortimerKnife3ChoseRemove = "mortimer_knife_3_chose_remove",
    MortimerKnife4Zombie = "mortimer_knife_4_zombie",
    MortimerKnife4ZombieDest = "mortimer_knife_4_zombie_dest",
    MortimerKnife4RemoveZombie = "mortimer_knife_4_remove_zombie",
    MortimerKnife4Choice = "mortimer_knife_4_choice",
    MortimerKnife4ChoseMove = "mortimer_knife_4_chose_move",
    MortimerKnife4ChoseRemove = "mortimer_knife_4_chose_remove",
    MortimerBrains0Zombie = "mortimer_brains_0_zombie",
    MortimerBrains0ZombieDest = "mortimer_brains_0_zombie_dest",
    MortimerBrains0RetrievedCard = "mortimer_brains_0_retrieved_card",
    MortimerBrains0Choice = "mortimer_brains_0_choice",
    MortimerBrains0ChoseMove = "mortimer_brains_0_chose_move",
    MortimerBrains0ChoseRetrieve = "mortimer_brains_0_chose_retrieve",
    MortimerBrains0EligibleCount = "mortimer_brains_0_eligible_count",
    MortimerBrains0CanRetrieve = "mortimer_brains_0_can_retrieve",
    MortimerBrains1Zombie = "mortimer_brains_1_zombie",
    MortimerBrains1ZombieDest = "mortimer_brains_1_zombie_dest",
    MortimerBrains1RetrievedCard = "mortimer_brains_1_retrieved_card",
    MortimerBrains1Choice = "mortimer_brains_1_choice",
    MortimerBrains1ChoseMove = "mortimer_brains_1_chose_move",
    MortimerBrains1ChoseRetrieve = "mortimer_brains_1_chose_retrieve",
    MortimerBrains1EligibleCount = "mortimer_brains_1_eligible_count",
    MortimerBrains1CanRetrieve = "mortimer_brains_1_can_retrieve",
    MortimerBrains2Zombie = "mortimer_brains_2_zombie",
    MortimerBrains2ZombieDest = "mortimer_brains_2_zombie_dest",
    MortimerBrains2RetrievedCard = "mortimer_brains_2_retrieved_card",
    MortimerBrains2Choice = "mortimer_brains_2_choice",
    MortimerBrains2ChoseMove = "mortimer_brains_2_chose_move",
    MortimerBrains2ChoseRetrieve = "mortimer_brains_2_chose_retrieve",
    MortimerBrains2EligibleCount = "mortimer_brains_2_eligible_count",
    MortimerBrains2CanRetrieve = "mortimer_brains_2_can_retrieve",
    MortimerBrains3Zombie = "mortimer_brains_3_zombie",
    MortimerBrains3ZombieDest = "mortimer_brains_3_zombie_dest",
    MortimerBrains3RetrievedCard = "mortimer_brains_3_retrieved_card",
    MortimerBrains3Choice = "mortimer_brains_3_choice",
    MortimerBrains3ChoseMove = "mortimer_brains_3_chose_move",
    MortimerBrains3ChoseRetrieve = "mortimer_brains_3_chose_retrieve",
    MortimerBrains3EligibleCount = "mortimer_brains_3_eligible_count",
    MortimerBrains3CanRetrieve = "mortimer_brains_3_can_retrieve",
    MortimerBrains4Zombie = "mortimer_brains_4_zombie",
    MortimerBrains4ZombieDest = "mortimer_brains_4_zombie_dest",
    MortimerBrains4RetrievedCard = "mortimer_brains_4_retrieved_card",
    MortimerBrains4Choice = "mortimer_brains_4_choice",
    MortimerBrains4ChoseMove = "mortimer_brains_4_chose_move",
    MortimerBrains4ChoseRetrieve = "mortimer_brains_4_chose_retrieve",
    MortimerBrains4EligibleCount = "mortimer_brains_4_eligible_count",
    MortimerBrains4CanRetrieve = "mortimer_brains_4_can_retrieve",
    MortimerDead0Zombie = "mortimer_dead_0_zombie",
    MortimerDead0ZombieDest = "mortimer_dead_0_zombie_dest",
    MortimerDead0Hero = "mortimer_dead_0_hero",
    MortimerDead0Choice = "mortimer_dead_0_choice",
    MortimerDead0ChoseMove = "mortimer_dead_0_chose_move",
    MortimerDead0ChoseDiscard = "mortimer_dead_0_chose_discard",
    MortimerDead1Zombie = "mortimer_dead_1_zombie",
    MortimerDead1ZombieDest = "mortimer_dead_1_zombie_dest",
    MortimerDead1Hero = "mortimer_dead_1_hero",
    MortimerDead1Choice = "mortimer_dead_1_choice",
    MortimerDead1ChoseMove = "mortimer_dead_1_chose_move",
    MortimerDead1ChoseDiscard = "mortimer_dead_1_chose_discard",
    MortimerDead2Zombie = "mortimer_dead_2_zombie",
    MortimerDead2ZombieDest = "mortimer_dead_2_zombie_dest",
    MortimerDead2Hero = "mortimer_dead_2_hero",
    MortimerDead2Choice = "mortimer_dead_2_choice",
    MortimerDead2ChoseMove = "mortimer_dead_2_chose_move",
    MortimerDead2ChoseDiscard = "mortimer_dead_2_chose_discard",
    MortimerDead3Zombie = "mortimer_dead_3_zombie",
    MortimerDead3ZombieDest = "mortimer_dead_3_zombie_dest",
    MortimerDead3Hero = "mortimer_dead_3_hero",
    MortimerDead3Choice = "mortimer_dead_3_choice",
    MortimerDead3ChoseMove = "mortimer_dead_3_chose_move",
    MortimerDead3ChoseDiscard = "mortimer_dead_3_chose_discard",
    MortimerDead4Zombie = "mortimer_dead_4_zombie",
    MortimerDead4ZombieDest = "mortimer_dead_4_zombie_dest",
    MortimerDead4Hero = "mortimer_dead_4_hero",
    MortimerDead4Choice = "mortimer_dead_4_choice",
    MortimerDead4ChoseMove = "mortimer_dead_4_chose_move",
    MortimerDead4ChoseDiscard = "mortimer_dead_4_chose_discard",
    CorpseSlamHero = "corpse_slam_hero",
    CorpseSlamZombie = "corpse_slam_zombie",
    CorpseSlamZombieDest = "corpse_slam_zombie_dest",
    CorpseSlamPushTarget = "corpse_slam_push_target",
    CorpseSlamChoice = "corpse_slam_choice",
    CorpseSlamChoseZombie = "corpse_slam_chose_zombie",
    CorpseSlamChoseMove = "corpse_slam_chose_move",
    CorpseSlamSelfDest = "corpse_slam_self_dest",
    MortimerBlue0Hero = "mortimer_blue_0_hero",
    MortimerBlue0Zombie = "mortimer_blue_0_zombie",
    MortimerBlue0ZombieDest = "mortimer_blue_0_zombie_dest",
    MortimerBlue0PushTarget = "mortimer_blue_0_push_target",
    MortimerBlue0Choice = "mortimer_blue_0_choice",
    MortimerBlue0ChoseZombie = "mortimer_blue_0_chose_zombie",
    MortimerBlue0ChoseMove = "mortimer_blue_0_chose_move",
    MortimerBlue0SelfDest = "mortimer_blue_0_self_dest",
    MortimerBlue1Hero = "mortimer_blue_1_hero",
    MortimerBlue1Zombie = "mortimer_blue_1_zombie",
    MortimerBlue1ZombieDest = "mortimer_blue_1_zombie_dest",
    MortimerBlue1PushTarget = "mortimer_blue_1_push_target",
    MortimerBlue1Choice = "mortimer_blue_1_choice",
    MortimerBlue1ChoseZombie = "mortimer_blue_1_chose_zombie",
    MortimerBlue1ChoseMove = "mortimer_blue_1_chose_move",
    MortimerBlue1SelfDest = "mortimer_blue_1_self_dest",
    MortimerBlue2Hero = "mortimer_blue_2_hero",
    MortimerBlue2Zombie = "mortimer_blue_2_zombie",
    MortimerBlue2ZombieDest = "mortimer_blue_2_zombie_dest",
    MortimerBlue2PushTarget = "mortimer_blue_2_push_target",
    MortimerBlue2Choice = "mortimer_blue_2_choice",
    MortimerBlue2ChoseZombie = "mortimer_blue_2_chose_zombie",
    MortimerBlue2ChoseMove = "mortimer_blue_2_chose_move",
    MortimerBlue2SelfDest = "mortimer_blue_2_self_dest",
    MortimerBlue3Hero = "mortimer_blue_3_hero",
    MortimerBlue3Zombie = "mortimer_blue_3_zombie",
    MortimerBlue3ZombieDest = "mortimer_blue_3_zombie_dest",
    MortimerBlue3PushTarget = "mortimer_blue_3_push_target",
    MortimerBlue3Choice = "mortimer_blue_3_choice",
    MortimerBlue3ChoseZombie = "mortimer_blue_3_chose_zombie",
    MortimerBlue3ChoseMove = "mortimer_blue_3_chose_move",
    MortimerBlue3SelfDest = "mortimer_blue_3_self_dest",
    MortimerBlue4Hero = "mortimer_blue_4_hero",
    MortimerBlue4Zombie = "mortimer_blue_4_zombie",
    MortimerBlue4ZombieDest = "mortimer_blue_4_zombie_dest",
    MortimerBlue4PushTarget = "mortimer_blue_4_push_target",
    MortimerBlue4Choice = "mortimer_blue_4_choice",
    MortimerBlue4ChoseZombie = "mortimer_blue_4_chose_zombie",
    MortimerBlue4ChoseMove = "mortimer_blue_4_chose_move",
    MortimerBlue4SelfDest = "mortimer_blue_4_self_dest",
    MortimerHordeReplaced = "mortimer_horde_replaced",
    KnifeAtkBonus = "knife_atk_bonus",
    KnifeTarget = "knife_target",
    BrainsTarget = "brains_target",
    DeadTarget = "dead_target",
    ZombieHex0 = "zombie_hex_0",
    ZombieHex1 = "zombie_hex_1",
    ZombieHex2 = "zombie_hex_2",
    ZombieHex3 = "zombie_hex_3",
    // Ignatia (`ign_{slot}_...`: a primeira execução da carta é a `a`, a repetição da ultimate a `b`)
    IgnAV1 = "ign_a_v1",
    IgnADest = "ign_a_dest",
    IgnABdest = "ign_a_bdest",
    IgnAOdest = "ign_a_odest",
    IgnAOrigin = "ign_a_origin",
    IgnACrossedObstacles = "ign_a_crossed_obstacles",
    IgnAMoveSucceeded = "ign_a_move_succeeded",
    IgnAM0 = "ign_a_m0",
    IgnAM1 = "ign_a_m1",
    IgnAM2 = "ign_a_m2",
    IgnAM3 = "ign_a_m3",
    IgnAChoice = "ign_a_choice",
    IgnAIsBlue = "ign_a_is_blue",
    IgnAIsOrange = "ign_a_is_orange",
    IgnALfTargets = "ign_a_lf_targets",
    IgnALfCanRepeat = "ign_a_lf_can_repeat",
    IgnALfTarget = "ign_a_lf_target",
    IgnALfChoice = "ign_a_lf_choice",
    IgnALfIsBlue = "ign_a_lf_is_blue",
    IgnALfIsOrange = "ign_a_lf_is_orange",
    IgnAIeTargets = "ign_a_ie_targets",
    IgnAIeCanRepeat = "ign_a_ie_can_repeat",
    IgnAIeTarget = "ign_a_ie_target",
    IgnAIeChoice = "ign_a_ie_choice",
    IgnAIeIsBlue = "ign_a_ie_is_blue",
    IgnAIeIsOrange = "ign_a_ie_is_orange",
    IgnBV1 = "ign_b_v1",
    IgnBDest = "ign_b_dest",
    IgnBBdest = "ign_b_bdest",
    IgnBOdest = "ign_b_odest",
    IgnBOrigin = "ign_b_origin",
    IgnBCrossedObstacles = "ign_b_crossed_obstacles",
    IgnBMoveSucceeded = "ign_b_move_succeeded",
    IgnBM0 = "ign_b_m0",
    IgnBM1 = "ign_b_m1",
    IgnBM2 = "ign_b_m2",
    IgnBM3 = "ign_b_m3",
    IgnBChoice = "ign_b_choice",
    IgnBIsBlue = "ign_b_is_blue",
    IgnBIsOrange = "ign_b_is_orange",
    IgnBLfTargets = "ign_b_lf_targets",
    IgnBLfCanRepeat = "ign_b_lf_can_repeat",
    IgnBLfTarget = "ign_b_lf_target",
    IgnBLfChoice = "ign_b_lf_choice",
    IgnBLfIsBlue = "ign_b_lf_is_blue",
    IgnBLfIsOrange = "ign_b_lf_is_orange",
    IgnBIeTargets = "ign_b_ie_targets",
    IgnBIeCanRepeat = "ign_b_ie_can_repeat",
    IgnBIeTarget = "ign_b_ie_target",
    IgnBIeChoice = "ign_b_ie_choice",
    IgnBIeIsBlue = "ign_b_ie_is_blue",
    IgnBIeIsOrange = "ign_b_ie_is_orange",
    // Contexto de ação (PerformPrimaryActionStep)
    PerformingCardOwnerId = "performing_card_owner_id",
    ReperformingCardId = "reperforming_card_id",
    TokenTypeOverride = "token_type_override",
    SkipMarkers = "skip_markers",
    SubstitutionActorId = "substitution_actor_id",
    // Marcadores (`steps/markers.py`)
    MarkerTargetId = "marker_target_id",
    // Fichas (`steps/markers.py`)
    ShadowDest = "shadow_dest",
    FearTarget = "fear_target",
    FearDest = "fear_dest",
    CrimsonDest = "crimson_dest",
    SwapMoveDest = "swap_move_dest",
    BfVictim1 = "bf_victim_1",
    BfDiscardCount = "bf_discard_count",
    BfCanRepeat = "bf_can_repeat",
    BfVictim2 = "bf_victim_2",
    BfrVictim1 = "bfr_victim_1",
    BfrVictim2 = "bfr_victim_2",
    BfrVictim3 = "bfr_victim_3",
    BfrVictim4 = "bfr_victim_4",
    BfrVictim5 = "bfr_victim_5",
    BfrVictim6 = "bfr_victim_6",
    BfrDiscardCount = "bfr_discard_count",
    BfrCanRepeat = "bfr_can_repeat",
    LeVictim = "le_victim",
    LeChoice = "le_choice",
    LeChoseDiscard = "le_chose_discard",
    LeChoseDefeat = "le_chose_defeat",
    LeMinionTarget = "le_minion_target",
    GgVictim = "gg_victim",
    GgChoice = "gg_choice",
    GgChoseDiscard = "gg_chose_discard",
    GgChoseDefeat = "gg_chose_defeat",
    GgMinionTargets = "gg_minion_targets",
    GgCurrentMinion = "gg_current_minion",
    DsHeroCount = "ds_hero_count",
    DsCondition = "ds_condition",
    DsChoice = "ds_choice",
    DsChoseImmunity = "ds_chose_immunity",
    DsChoseRetrieval = "ds_chose_retrieval",
    DsRetrievedCard = "ds_retrieved_card",
    DsUltRetrievedCard = "ds_ult_retrieved_card",
    DsUltImmunityChoice = "ds_ult_immunity_choice",
    DsUltWantsImmunity = "ds_ult_wants_immunity",
    SjChoice = "sj_choice",
    SjChoseRanged = "sj_chose_ranged",
    SjVictimA = "sj_victim_a",
    SjChoseAdjacent = "sj_chose_adjacent",
    SjVictimB = "sj_victim_b",
    SjUltVictimB = "sj_ult_victim_b",
    SjUltVictimA = "sj_ult_victim_a",
    SjForcedDest = "sj_forced_dest",
    SjSavedActor = "sj_saved_actor",
    SjSavedActorUnused = "sj_saved_actor_unused",
    TrailHex0 = "_trail_hex_0",
    TrailHex1 = "_trail_hex_1",
    TrailHex2 = "_trail_hex_2",
    TrailHex3 = "_trail_hex_3",
    OverflowTokenToRemove = "overflow_token_to_remove",
    TargetId = "target_id",
    // Swift
    ShotgunVictim = "shotgun_victim",
    ShotgunBystander = "shotgun_bystander",
    JumpDest = "jump_dest",
    JumpPushTarget = "jump_push_target",
    JumpPushDistance = "jump_push_distance",
    SuppressVictim = "suppress_victim",
    BounceOrigin = "bounce_origin",
    BounceDest = "bounce_dest",
    MfdMinion = "mfd_minion",
    MfdDest = "mfd_dest",
    HsMinions = "hs_minions",
    HsMinion = "hs_minion",
    HsDest = "hs_dest",
    DelayedJumpDest = "delayed_jump_dest",
    ReloadChoice = "reload_choice",
    ReloadPerform = "reload_perform",
    ReloadCard = "reload_card",
    ReloadDefeat = "reload_defeat",
    ReloadMinion = "reload_minion",
    DtTargets = "dt_targets",
    DtTarget = "dt_target",
    DtDistance = "dt_distance",
    // Cutter
    BombardTarget1 = "bombard_target_1",
    BombardTarget2 = "bombard_target_2",
    SwapMinion = "swap_minion",
    CoinChoice = "coin_choice",
    ChoseCoins = "chose_coins",
    SelfHero = "self",
    ChargeOrigin = "charge_origin",
    ChargeDest = "charge_dest",
    ChargeVictim = "charge_victim",
    ChoseAdjacent = "chose_adjacent",
    TumbleVictim = "tumble_victim",
    TumbleSelf = "tumble_self",
    AwayRef = "away_ref",
    RetreatDest = "retreat_dest",
    GrappleTarget = "grapple_target",
    PlankChoice = "plank_choice",
    ChosePush = "chose_push",
    PlankVictim = "plank_victim",
    PlankBefore = "plank_before",
    PushDist = "push_dist",
    CrossedZone = "crossed_zone",
    PlankMinion = "plank_minion",
    UltPrevCardId = "ult_prev_card_id",
    /// Onde o `MoveTowardTargetStep` guarda a casa de chegada.
    TowardDest = "_toward_dest",
    // Silverarrow
    RainVictim1 = "rain_victim_1",
    RainFirstIsHero = "_rain_first_is_hero",
    RainFirstWasHero = "rain_first_was_hero",
    RainVictim2 = "rain_victim_2",
    RainVictim3 = "rain_victim_3",
    SentinelVictim = "sentinel_victim",
    DragTarget = "drag_target",
    DragStartHex = "drag_start_hex",
    DragDest = "drag_dest",
    DragDistanceMoved = "drag_distance_moved",
    DanceDest = "dance_dest",
    DisorientTarget = "disorient_target",
    DisorientDest = "disorient_dest",
    DisorientSelfDest = "disorient_self_dest",
    GiftHero = "gift_hero",
    GiftCard = "gift_card",
    WildHuntDest = "wild_hunt_dest",
    // Takahide
    TkAlly = "tk_ally",
    TkAllyDiscard = "tk_ally_discard",
    TkAllyDiscardCount = "tk_ally_discard_count",
    TkHasDiscard = "tk_has_discard",
    TkSelf = "tk_self",
    TkRetrieve = "tk_retrieve",
    TkSelfMove = "tk_self_move",
    TkAllyMove = "tk_ally_move",
    TkDiscardOwner = "tk_discard_owner",
    TkColorCard = "tk_color_card",
    TkColor = "tk_color",
    TkVictim1 = "tk_victim_1",
    TkVictim2 = "tk_victim_2",
    TkVictim1Discard = "tk_victim_1_discard",
    TkVictim2Discard = "tk_victim_2_discard",
    TkSwapHero = "tk_swap_hero",
    TkSwapCard = "tk_swap_card",
    DeckSwapCard = "deck_swap_card",
    // Tigerclaw
    PreMoveHex = "pre_move_hex",
    PostMoveHex = "post_move_hex",
    SidestepHex = "sidestep_hex",
    EvadeMoveHex = "evade_move_hex",
    StealVictim = "steal_victim",
    StoleCoins = "stole_coins",
    StealAmount = "steal_amount",
    TerrainCount = "terrain_count",
    CanBlend = "can_blend",
    BlendHex = "blend_hex",
    BlinkVictim = "blink_victim",
    BlinkDest = "blink_dest",
    PoisonTarget = "poison_target",
    FriendlyAdjacentCount = "friendly_adjacent_count",
    HasFlanking = "has_flanking",
    CdRepeatDest = "cd_repeat_dest",
    // Bain
    GuessActor = "guess_actor",
    GuessVictim = "guess_victim",
    ChosenCard = "chosen_card",
    GuessedColor = "guessed_color",
    GuessCorrect = "guess_correct",
    GuessWrong = "guess_wrong",
    RGuessActor = "r_guess_actor",
    RGuessVictim = "r_guess_victim",
    RChosenCard = "r_chosen_card",
    RGuessedColor = "r_guessed_color",
    RGuessCorrect = "r_guess_correct",
    RGuessWrong = "r_guess_wrong",
    WndyCanRepeat = "wndy_can_repeat",
    WndyCoinsOnly = "wndy_coins_only",
    WndyChoice = "wndy_choice",
    ChoseRepeat = "chose_repeat",
    HcChoice = "hc_choice",
    ChoseBounty = "chose_bounty",
    HsChoice = "hs_choice",
    ChoseBountyFirst = "chose_bounty_first",
    ChoseAdjacentFirst = "chose_adjacent_first",
    HsSecondVictim = "hs_second_victim",
    HsAdjacentFirstSecondVictim = "hs_adjacent_first_second_victim",
    BountyTarget = "bounty_target",
    RetrieveTarget = "retrieve_target",
    TargetRetrieveCard = "target_retrieve_card",
    ActorRetrieveCard = "actor_retrieve_card",
    GohActor = "goh_actor",
    GohTarget = "goh_target",
    GohDest = "goh_dest",
    // Dodger
    DeathTrapExclude = "death_trap_exclude",
    DeathTrapVictim = "death_trap_victim",
    FodChoice = "fod_choice",
    MfodChoice = "mfod_choice",
    ChoseMeleeFirst = "chose_melee_first",
    ChoseRangedFirst = "chose_ranged_first",
    MfodSecondVictim = "mfod_second_victim",
    MfodRangedFirstSecondVictim = "mfod_ranged_first_second_victim",
    RazorChoice = "razor_choice",
    SkullMinion = "skull_minion",
    SkullDest = "skull_dest",
    SkullMinions = "skull_minions",
    CurrentSkullMinion = "current_skull_minion",
    /// Onde o `RespawnMinionAtHexStep` guarda a casa escolhida enquanto pergunta o lacaio.
    LaneRespawnHex = "lane_respawn_hex",
    // Widget
    WidgetId = "widget_id",
    DragonBondChoice = "dragon_bond_choice",
    DragonBondPlace = "dragon_bond_place",
    PyroPlaceHex = "pyro_place_hex",
    DragonBondMove = "dragon_bond_move",
    DragonBondPyro = "dragon_bond_pyro",
    DragonBondOrder = "dragon_bond_order",
    DragonBondWidgetFirst = "dragon_bond_widget_first",
    DragonBondWidgetDestFirst = "dragon_bond_widget_dest_first",
    DragonBondPyroDestSecond = "dragon_bond_pyro_dest_second",
    DragonBondPyroFirst = "dragon_bond_pyro_first",
    DragonBondPyroDestFirst = "dragon_bond_pyro_dest_first",
    DragonBondWidgetDestSecond = "dragon_bond_widget_dest_second",
    PyroId = "pyro_id",
    PyroDest = "pyro_dest",
    PyroSwapId = "pyro_swap_id",
    PyroSwapTarget = "pyro_swap_target",
    PyroSkillId = "pyro_skill_id",
    PyroAdjacentMinion = "pyro_adjacent_minion",
    DragPyroId = "drag_pyro_id",
    DragEnemyId = "drag_enemy_id",
    DragPyroDest = "drag_pyro_dest",
    CoDragPartnerDest = "co_drag_partner_dest",
    PyroBreathId = "pyro_breath_id",
    BreathTarget = "breath_target",
    FightAsOneInitialTarget = "fight_as_one_initial_target",
    FightAsOneSkillCard = "fight_as_one_skill_card",
    DragonKnightSkillCard = "dragon_knight_skill_card",
    // Mrak
    SeismicVictim = "seismic_victim",
    SeismicVictim2 = "seismic_victim_2",
    RockslideUnit = "rockslide_unit",
    RockslideDest = "rockslide_dest",
    RockslideUnit2 = "rockslide_unit_2",
    RockslideDest2 = "rockslide_dest_2",
    StompUnit = "stomp_unit",
    StompDest = "stomp_dest",
    StompVacated = "stomp_vacated",
    StompUnit2 = "stomp_unit_2",
    StompDest2 = "stomp_dest_2",
    StompVacated2 = "stomp_vacated_2",
    RollingDest = "rolling_dest",
    BoulderTarget = "boulder_target",
    BoulderTargetOrigin = "boulder_target_origin",
    BoulderPushDist = "boulder_push_dist",
    BoulderFollowDest = "boulder_follow_dest",
    GripHero = "grip_hero",
    GripHex0 = "grip_hex_0",
    GripHex1 = "grip_hex_1",
    GripHex2 = "grip_hex_2",
    FissureTarget = "fissure_target",
    FissureDirRef = "fissure_dir_ref",
    FissureRockHexes = "fissure_rock_hexes",
    RsRetrieveCard = "rs_retrieve_card",
    /// A ultimate do Mrak (Rock and a Hard Place): a bandeira de "já usada neste turno", a
    /// escolha e as vítimas.
    RockUltimateUsed = "rock_ultimate_used",
    RockUltChoice = "rock_ult_choice",
    RockUltYes = "rock_ult_yes",
    RockUltAffected = "_rock_ult_affected",
    RockUltVictim = "_rock_ult_victim",
    /// Onde o `PlaceTokensInLineStep` guarda cada casa para o `PlaceTokenStep` que a preenche.
    LineRockHex0 = "_line_rock_hex_0",
    LineRockHex1 = "_line_rock_hex_1",
    LineRockHex2 = "_line_rock_hex_2",
}

impl std::fmt::Display for Key {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}

/// Um valor do contexto. Fica dinâmico porque a mesma chave de carta (`output_key`) guarda o
/// que a carta escolher: unidade, casa, carta ou número.
#[derive(Clone, Debug, PartialEq)]
pub enum Val {
    /// A chave existe com `None` (o Python distingue de chave ausente em `in` e `pop`).
    None,
    Bool(bool),
    Int(i64),
    Str(&'static str),
    Entity(EntityId),
    Card(CardId),
    Hex(Hex),
    Action(Action),
    Key(Key),
    /// Uma cor de carta (`card.color.value` guardado no contexto, o `card_color_key` do
    /// `SelectStep`, a cor nomeada em `ChooseCardColorStep` e `GuessCardColorStep`).
    Color(crate::data::Color),
    List(Vec<Val>),
}

impl Val {
    /// Verdade do Python: `None`, falso, 0, texto vazio e lista vazia são falsos.
    pub fn truthy(&self) -> bool {
        match self {
            Val::None => false,
            Val::Bool(b) => *b,
            Val::Int(n) => *n != 0,
            Val::Str(s) => !s.is_empty(),
            Val::List(v) => !v.is_empty(),
            _ => true,
        }
    }

    pub fn entity(&self) -> Option<EntityId> {
        match self {
            Val::Entity(e) => Some(*e),
            Val::None => None,
            v => panic!("esperava entidade, veio {v:?}"),
        }
    }

    pub fn int(&self) -> Option<i64> {
        match self {
            Val::Int(n) => Some(*n),
            Val::None => None,
            v => panic!("esperava número, veio {v:?}"),
        }
    }
}

/// O contexto de execução: poucas chaves vivas por vez, então um vetor pequeno com busca linear
/// por um byte. Medido na régua contra um array indexado pela chave (07/12/2026): o vetor foi
/// ~4% mais rápido, porque copiar o estado copia só as chaves vivas.
#[derive(Clone, Debug, Default)]
pub struct Ctx(Vec<(Key, Val)>);

impl Ctx {
    pub fn get(&self, k: Key) -> Option<&Val> {
        self.0.iter().find(|(key, _)| *key == k).map(|(_, v)| v)
    }

    /// `context.get(k)` que não seja `None`.
    pub fn some(&self, k: Key) -> Option<&Val> {
        self.get(k).filter(|v| **v != Val::None)
    }

    pub fn entity(&self, k: Key) -> Option<EntityId> {
        self.some(k).and_then(Val::entity)
    }

    pub fn truthy(&self, k: Key) -> bool {
        self.get(k).is_some_and(Val::truthy)
    }

    pub fn set(&mut self, k: Key, v: Val) {
        match self.0.iter_mut().find(|(key, _)| *key == k) {
            Some(slot) => slot.1 = v,
            None => self.0.push((k, v)),
        }
    }

    pub fn remove(&mut self, k: Key) -> Option<Val> {
        let i = self.0.iter().position(|(key, _)| *key == k)?;
        Some(self.0.swap_remove(i).1)
    }

    pub fn clear(&mut self) {
        self.0.clear();
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    /// `push_action_context` (`steps/phases.py`): guarda as chaves da ação de fora (só as
    /// presentes, como pares [chave, valor]) e põe a carta da ação aninhada no lugar.
    pub fn push_action_context(&mut self, action: Action, card: CardId, owner: EntityId) {
        let saved: Vec<Val> = ACTION_CONTEXT_KEYS
            .iter()
            .filter_map(|&k| Some(Val::List(vec![Val::Key(k), self.get(k)?.clone()])))
            .collect();
        match self
            .0
            .iter_mut()
            .find(|(k, _)| *k == Key::ActionContextStack)
        {
            Some((_, Val::List(stack))) => stack.push(Val::List(saved)),
            _ => self.set(Key::ActionContextStack, Val::List(vec![Val::List(saved)])),
        }
        self.set(Key::CurrentActionType, Val::Action(action));
        self.set(Key::CurrentCardId, Val::Card(card));
        self.set(Key::PerformingCardId, Val::Card(card));
        self.set(Key::PerformingCardOwnerId, Val::Entity(owner));
        self.set(Key::ReperformingCardId, Val::Card(card));
    }

    /// `restore_action_context` (`steps/phases.py`): volta as chaves da ação de fora.
    pub fn restore_action_context(&mut self) {
        let Some(Val::List(mut stack)) = self.remove(Key::ActionContextStack) else {
            return;
        };
        let Some(Val::List(saved)) = stack.pop() else {
            return;
        };
        for k in ACTION_CONTEXT_KEYS {
            self.remove(k);
        }
        for pair in saved {
            if let Val::List(mut kv) = pair
                && let (Some(v), Some(Val::Key(k))) = (kv.pop(), kv.pop())
            {
                self.set(k, v);
            }
        }
        if !stack.is_empty() {
            self.set(Key::ActionContextStack, Val::List(stack));
        }
    }
}

/// `ACTION_CONTEXT_KEYS` (`steps/phases.py`): o que uma ação aninhada troca e devolve.
const ACTION_CONTEXT_KEYS: [Key; 9] = [
    Key::CurrentActionType,
    Key::CurrentCardId,
    Key::PerformingCardId,
    Key::PerformingCardOwnerId,
    Key::ReperformingCardId,
    Key::TokenTypeOverride,
    Key::SkipMarkers,
    Key::SubstitutionActorId,
    Key::RepeatedAction,
];

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn set_get_remove_and_python_none() {
        let mut ctx = Ctx::default();
        assert!(ctx.is_empty());
        ctx.set(Key::VictimId, Val::Entity(3));
        ctx.set(Key::HeroDied, Val::None);
        ctx.set(Key::VictimId, Val::Entity(4));
        assert_eq!(ctx.entity(Key::VictimId), Some(4));
        // Chave presente com `None`: `get` vê, `some` não, e não é verdadeira.
        assert_eq!(ctx.get(Key::HeroDied), Some(&Val::None));
        assert_eq!(ctx.some(Key::HeroDied), None);
        assert!(!ctx.truthy(Key::HeroDied));
        assert_eq!(ctx.remove(Key::VictimId), Some(Val::Entity(4)));
        assert_eq!(ctx.remove(Key::VictimId), None);
        assert_eq!(Key::MeeleeVictimId.as_str(), "meelee_victim_id");
    }
}
