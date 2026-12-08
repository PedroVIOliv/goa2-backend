//! Refazer a partida do log (`engine::replay`): o que o servidor guarda e o que o reinício e o
//! rewind refazem.
//!
//! Joga partidas pela sessão exatamente como o servidor (cada jogada aceita vira um registro, com a
//! rodada e o turno de **antes**), refaz o log e confere: o estado (o resumo do gravador do Python)
//! e o pedido em aberto, **com o mesmo `request_id`**, em vários pontos. Não confere contra o
//! Python: isso é do log cruzado (`tools/servidor/`).

use goa2::data::{HeroDef, heroes};
use goa2::domain::board::Board;
use goa2::domain::state::{Game, GameType, Phase, State, digest};
use goa2::domain::wire::selection_json;
use goa2::engine::replay::{
    ReplayError, Replayed, Setup, build, count_rewinds, effective_indices, restore, rewind,
};
use goa2::engine::session::GameOptions;
use goa2::engine::{Player, ReqKind, Sel};
use serde_json::{Value, json};

fn fnv(text: &str) -> u64 {
    text.bytes().fold(0xcbf2_9ce4_8422_2325, |h, b| {
        (h ^ u64::from(b)).wrapping_mul(0x0000_0100_0000_01b3)
    })
}

fn setup(red: &[&str], blue: &[&str], seed: u128) -> Setup {
    Setup {
        map: "forgotten_island".into(),
        red: red.iter().map(|s| s.to_string()).collect(),
        blue: blue.iter().map(|s| s.to_string()).collect(),
        game_type: GameType::Quick,
        cheats: false,
        seed,
        tie_breaker: None,
        rules_version: 12,
        time_control: None,
    }
}

fn board() -> Board {
    Board::builtin("forgotten_island").unwrap()
}

const OPTIONS: GameOptions = GameOptions { undo: true };

/// Quem responde e o que responde, para a opção `pick` do pedido (a mesma conta de `rollback.rs`).
fn answer(game: &Game, st: &State, pick: usize) -> (u8, Value) {
    let request = st.request.as_ref().unwrap();
    let option = request.options.get(pick).copied();
    let selection = match option {
        Some(Sel::Card(c)) if request.kind == ReqKind::UpgradePhase => {
            let owner = game.card_owner(c).unwrap();
            json!({"hero_id": game.heroes[owner as usize].id, "card_id": game.cards[c as usize].id})
        }
        Some(o) => selection_json(game, st, &o),
        None => json!("SKIP"),
    };
    let hero = match (request.player, option) {
        (Player::Hero(h), _) => h,
        (_, Some(Sel::Entity(e))) if st.hero_of(e).is_some() => st.hero_of(e).unwrap(),
        (_, Some(Sel::Card(c))) => game.card_owner(c).unwrap_or(0),
        (Player::Team(t), _) => game.heroes.iter().position(|h| h.team == t).unwrap() as u8,
        _ => 0,
    };
    (hero, selection)
}

/// O que se confere de uma partida: o estado e o pedido em aberto (com o `request_id`).
fn look(r: &Replayed) -> (Value, Option<Value>) {
    (
        digest(&r.game, &r.st),
        r.session.input_request(&r.game, &r.st),
    )
}

/// Uma partida ao vivo que vai escrevendo o log como o servidor.
struct Table {
    rep: Replayed,
    records: Vec<Value>,
    /// O estado e o pedido em aberto depois de cada decisão `k` (o 0 é o começo).
    seen: Vec<(Value, Option<Value>)>,
    salt: u64,
}

impl Table {
    fn new(setup: &Setup, heroes: &[HeroDef], salt: u64) -> Table {
        let rep = build(setup, board(), heroes, OPTIONS, 0).unwrap();
        let seen = vec![look(&rep)];
        Table {
            rep,
            records: Vec::new(),
            seen,
            salt,
        }
    }

    /// Continua uma partida refeita: o log e o estado seguem de onde estão.
    fn resume(rep: Replayed, records: Vec<Value>, salt: u64) -> Table {
        let seen = vec![look(&rep)];
        Table {
            rep,
            records,
            seen,
            salt,
        }
    }

    fn push(&mut self, kind: &str, hero: u8, round: u16, turn: u8, extra: Value) {
        let mut record = json!({
            "type": kind, "r": round, "t": turn,
            "hero": self.rep.game.heroes[hero as usize].id,
        });
        if let (Some(map), Value::Object(more)) = (record.as_object_mut(), extra) {
            map.extend(more);
        }
        self.records.push(record);
        self.seen.push(look(&self.rep));
    }

    /// Uma decisão. `false` com a partida acabada.
    fn step(&mut self) -> bool {
        if self.rep.st.phase == Phase::GameOver {
            return false;
        }
        let (round, turn) = (self.rep.st.round, self.rep.st.turn);
        let n = self.records.len() as u64;
        let Replayed { game, st, session } = &mut self.rep;
        if st.phase == Phase::Planning {
            let hero = (0..st.heroes.len() as u8)
                .find(|h| !st.pending_inputs.iter().any(|(p, _)| p == h))
                .unwrap();
            let hand: Vec<String> = st.heroes[hero as usize]
                .hand
                .iter()
                .map(|c| game.cards[*c as usize].id.clone())
                .collect();
            if hand.is_empty() {
                session.pass_turn(game, st, hero).unwrap();
                self.push("pass", hero, round, turn, json!({}));
            } else {
                let at = fnv(&format!("{hand:?}{round}{turn}{}", self.salt)) as usize % hand.len();
                session.commit_card(game, st, hero, &hand[at]).unwrap();
                let card = hand[at].clone();
                self.push("commit", hero, round, turn, json!({"card": card}));
            }
            return true;
        }
        let request = st.request.as_ref().unwrap();
        let (can_rollback, player) = (request.can_rollback, request.player);
        let count = request.options.len() + usize::from(request.can_skip);
        // De vez em quando desfaz, e de vez em quando uma escolha da resolução vira automática
        // (como o relógio e os bots fazem): o log precisa repetir as duas coisas.
        if can_rollback && n % 5 == 3 {
            let Player::Hero(hero) = player else {
                panic!("o desfazer é do dono do turno");
            };
            session.rollback(game, st, hero).unwrap();
            self.push("rollback", hero, round, turn, json!({}));
            return true;
        }
        let automatic = st.phase == Phase::Resolution && n % 11 == 4;
        let request_json = session.input_request(game, st).unwrap();
        let key = format!("{}{round}{turn}{}", request_json["prompt"], self.salt);
        let (hero, selection) = answer(game, st, fnv(&key) as usize % count);
        if automatic {
            session.freeze_rollback(st);
        }
        let id = request_json["request_id"].as_str().unwrap();
        session
            .submit(game, st, hero, id, &selection)
            .unwrap_or_else(|e| panic!("resposta recusada ({e}): {selection}"));
        let extra = if automatic {
            json!({"sel": selection, "automatic": true})
        } else {
            json!({"sel": selection})
        };
        self.push("input", hero, round, turn, extra);
        true
    }

    fn play(&mut self, steps: usize) {
        for _ in 0..steps {
            if !self.step() {
                break;
            }
        }
    }
}

fn catalog() -> Vec<HeroDef> {
    heroes().unwrap()
}

/// Refaz o log (inteiro ou um pedaço dele) como o primeiro acesso depois de um reinício.
fn restored(setup: &Setup, records: &[Value], catalog: &[HeroDef]) -> Replayed {
    restore(setup, records, board(), catalog, OPTIONS)
        .unwrap_or_else(|e| panic!("log que não se refaz: {e}"))
}

#[test]
fn a_128_bit_seed_survives_the_header() {
    // Mais que `u64` e mais que o `f64` do `Value`: só lendo por tipo o número sai exato.
    let seed: u128 = (1 << 127) + 0x1234_5678_9abc_def0_1357_9bdf_0246_8ace;
    let line = format!(
        r#"{{"v":1,"type":"setup","game_id":"x","map":"forgotten_island","red":["Arien"],"blue":["Brogan"],"game_type":"LONG","cheats":false,"seed":{seed},"tie_breaker_team":null,"player_names":{{}},"rules_version":12,"time_control":null,"engine":"t","created_at":1.5,"ts":1.5}}"#
    );
    let parsed = Setup::parse(&line).unwrap();
    assert_eq!(parsed.seed, seed);
    assert_eq!(parsed.game_type, GameType::Long);
    assert_eq!(parsed.rules_version, 12);
    assert!(parsed.time_control.is_none());
    // O que o servidor escreve é lido de volta igual (a escrita é do servidor; aqui, o `to_string`
    // do número, que é o que o Python grava).
    assert_eq!(seed.to_string().parse::<u128>().unwrap(), seed);
}

#[test]
fn headers_that_are_unusable_say_why() {
    let base = |extra: &str| {
        format!(
            r#"{{"type":"setup","map":"forgotten_island","red":["Arien"],"blue":["Brogan"],"seed":7{extra}}}"#
        )
    };
    // Sem `rules_version` é uma partida de antes do versionamento (versão 0).
    let old = Setup::parse(&base("")).unwrap();
    assert_eq!(old.rules_version, 0);
    let r = build(&old, board(), &catalog(), OPTIONS, 0).err().unwrap();
    assert_eq!(r, ReplayError::Rules(0));
    // Outra versão de regras: recusada, com a versão no texto.
    let other = Setup::parse(&base(r#","rules_version":9"#)).unwrap();
    assert!(
        build(&other, board(), &catalog(), OPTIONS, 0)
            .err()
            .unwrap()
            .to_string()
            .contains("rules version 9")
    );
    // Relógio: o cabeçalho com `time_control` válido se refaz (o relógio mora no servidor); um
    // que não valida é cabeçalho inutilizável.
    let timed = Setup::parse(&base(
        r#","rules_version":12,"time_control":{"planning_allowance_seconds":30,"resolution_allowance_seconds":20,"response_grant_seconds":10,"initial_time_bank_seconds":60,"time_bank_increment_seconds":5,"max_time_bank_seconds":120,"upgrade_allowance_seconds":30}"#,
    ))
    .unwrap();
    assert!(timed.time_control.is_some());
    assert!(build(&timed, board(), &catalog(), OPTIONS, 0).is_ok());
    assert!(matches!(
        Setup::parse(&base(r#","rules_version":12,"time_control":{"x":1}"#)),
        Err(ReplayError::Setup(_))
    ));
    // Não é cabeçalho, e semente em texto.
    assert!(Setup::parse(r#"{"type":"commit"}"#).is_err());
    assert!(Setup::parse(&base("").replace("7", "\"abc\"")).is_err());
    assert!(Setup::parse("isto não é json").is_err());
    // Herói que o servidor não joga.
    let mut unknown = Setup::parse(&base(r#","rules_version":12"#)).unwrap();
    unknown.red = vec!["Cordelia".into()];
    assert!(matches!(
        build(&unknown, board(), &catalog(), OPTIONS, 0),
        Err(ReplayError::Unsupported(_))
    ));
}

#[test]
fn rewinds_move_the_cursor_and_never_cut_the_log() {
    let rec = |kind: &str| json!({"type": kind, "r": 1, "t": 1, "hero": "hero_arien"});
    let rw = |to: usize| json!({"type": "ov_rewind", "to": to, "hero": "hero_arien"});
    // 0 1 2 3 [4: volta a 2] 5 6 [7: volta a 5] 8
    let log: Vec<Value> = vec![
        rec("commit"),
        rec("input"),
        rec("input"),
        rec("input"),
        rw(2),
        rec("input"),
        rec("input"),
        rw(5),
        rec("input"),
    ];
    // Antes de qualquer rewind: tudo conta.
    assert_eq!(effective_indices(&log, 4).unwrap(), [0, 1, 2, 3]);
    // Depois do primeiro (`to = 2`: antes do registro 2): o 2 e o 3 ficam para trás.
    assert_eq!(effective_indices(&log, 7).unwrap(), [0, 1, 5, 6]);
    // O segundo volta antes do registro 5, que é o primeiro de depois do primeiro rewind: sobra
    // só o que valia ali (`[0, 1]`), e continua no 8.
    assert_eq!(effective_indices(&log, 9).unwrap(), [0, 1, 8]);
    // Alvo dentro do trecho já refeito.
    assert_eq!(effective_indices(&log, 6).unwrap(), [0, 1, 5]);
    assert_eq!(effective_indices(&log, 0).unwrap(), Vec::<usize>::new());
    assert_eq!(count_rewinds(&log), 2);
    // Fora do log, e rewind que aponta para frente (nunca acontece, e recursão infinita no Python).
    assert!(effective_indices(&log, 10).is_err());
    let forward = vec![rec("commit"), rw(5)];
    assert!(effective_indices(&forward, 2).is_err());
}

#[test]
fn a_long_chain_of_rewinds_does_not_overflow_the_stack() {
    let mut log: Vec<Value> = vec![json!({"type": "input"})];
    for _ in 0..60_000 {
        // Cada rewind volta ao começo do log: a cadeia de dependências é do tamanho do log.
        let to = log.len();
        log.push(json!({"type": "ov_rewind", "to": to}));
    }
    assert_eq!(effective_indices(&log, log.len()).unwrap(), [0]);
}

#[test]
fn a_restart_gives_back_the_same_game_and_the_same_open_request() {
    let catalog = catalog();
    for (red, blue) in [
        (&["Arien"][..], &["Brogan"][..]),
        (&["Rowenna"], &["Misa"]),
        (&["Arien", "Rowenna"], &["Brogan", "Misa"]),
    ] {
        for seed in 1..=3u128 {
            let setup = setup(red, blue, seed);
            let mut table = Table::new(&setup, &catalog, seed as u64);
            let mut checked = 0;
            while table.step() {
                let k = table.records.len();
                // Cada decisão até 40 e depois uma em cada 53: o log cortado em `k` registros
                // tem de dar a partida de `k` decisões, com o mesmo pedido e o mesmo id.
                if k <= 40 || k.is_multiple_of(53) {
                    let back = restored(&setup, &table.records[..k], &catalog);
                    assert_eq!(
                        look(&back),
                        table.seen[k],
                        "{red:?} x {blue:?} semente {seed}, {k}"
                    );
                    checked += 1;
                }
            }
            assert!(checked > 40);
            assert!(table.records.iter().any(|r| r["type"] == "rollback"));
            assert!(table.records.iter().any(|r| r["automatic"] == true));
            let back = restored(&setup, &table.records, &catalog);
            assert_eq!(look(&back), *table.seen.last().unwrap());
            assert_eq!(back.st.phase, Phase::GameOver);
        }
    }
}

#[test]
fn rewinding_goes_back_to_the_moment_before_a_decision_and_the_game_goes_on() {
    let catalog = catalog();
    let setup = setup(&["Arien"], &["Brogan"], 11);
    let mut table = Table::new(&setup, &catalog, 1);
    table.play(240);
    let total = table.records.len();
    assert!(total > 200);

    // Para cada alvo `to`: a partida de `to` decisões, igual à que se viu ali.
    for to in [0, 1, 7, 100, total - 1, total] {
        let back = rewind(&setup, &table.records, to, board(), &catalog, OPTIONS).unwrap();
        assert_eq!(digest(&back.game, &back.st), table.seen[to].0, "to={to}");
    }
    assert!(
        rewind(
            &setup,
            &table.records,
            total + 1,
            board(),
            &catalog,
            OPTIONS
        )
        .is_err()
    );

    // Rewind de verdade: volta a 100, acrescenta o `ov_rewind`, joga de outro jeito e refaz tudo.
    let back = rewind(&setup, &table.records, 100, board(), &catalog, OPTIONS).unwrap();
    // O pedido de depois do rewind não repete nenhum id de antes: ids novos, como no Python.
    let before = &table.seen[100].1;
    let after = look(&back).1;
    assert_eq!(
        before.as_ref().map(|r| r.get("prompt").cloned()),
        after.as_ref().map(|r| r.get("prompt").cloned()),
        "o mesmo pedido"
    );
    if let (Some(a), Some(b)) = (before, &after) {
        assert_ne!(a["request_id"], b["request_id"], "id novo depois do rewind");
    }
    let mut records = table.records.clone();
    records.push(json!({"type": "ov_rewind", "r": 1, "t": 1, "hero": "hero_arien", "to": 100}));
    let mut next = Table::resume(back, records, 99);
    next.play(150);
    assert!(next.records.len() > total + 100);

    // O log inteiro, com o rewind no meio: o mesmo estado e o mesmo pedido que ao vivo.
    let restart = restored(&setup, &next.records, &catalog);
    assert_eq!(look(&restart), *next.seen.last().unwrap());

    // Um segundo rewind, para dentro do trecho que já tinha sido desfeito.
    // O registro `total` é o `ov_rewind`; `total + 5` é a partida de 100 decisões antigas mais 4 do
    // trecho novo, e é a que se viu depois de 4 decisões de `next`.
    let again = rewind(&setup, &next.records, total + 5, board(), &catalog, OPTIONS).unwrap();
    let live = effective_indices(&next.records, total + 5).unwrap();
    assert_eq!(live.len(), 100 + 4);
    assert_eq!(digest(&again.game, &again.st), next.seen[4].0);
}

#[test]
fn a_log_that_cannot_be_replayed_is_reported_with_the_decision() {
    let catalog = catalog();
    let setup = setup(&["Arien"], &["Brogan"], 5);
    let mut table = Table::new(&setup, &catalog, 1);
    table.play(30);
    let mut bad = table.records.clone();
    // Uma carta que não está na mão: o que acontece quando as regras mudam.
    let at = bad.iter().position(|r| r["type"] == "commit").unwrap();
    bad[at]["card"] = json!("carta_que_nao_existe");
    let err = restore(&setup, &bad, board(), &catalog, OPTIONS)
        .err()
        .unwrap();
    assert!(
        matches!(&err, ReplayError::Record { index: Some(i), .. } if *i == at),
        "{err}"
    );
    assert!(err.to_string().contains(&format!("decision {at}")), "{err}");
    // Um override sem `op` (se refaz, F7) e um tipo que ninguém conhece são registros que o motor
    // recusa, não um tipo que falta portar.
    for (kind, unsupported) in [("ov_unstick", false), ("ov_patch", false), ("xyz", false)] {
        let mut log = table.records.clone();
        log.push(json!({"type": kind, "hero": "hero_arien"}));
        let err = restore(&setup, &log, board(), &catalog, OPTIONS)
            .err()
            .unwrap();
        assert_eq!(
            matches!(err, ReplayError::Unsupported(_)),
            unsupported,
            "{err}"
        );
    }
    // `finish_planning` e `uncommit` se refazem (F11): fora do planejamento são registros que o
    // motor recusa, como qualquer outro.
    for kind in ["finish_planning", "uncommit"] {
        let mut log = table.records.clone();
        log.push(json!({"type": kind, "hero": "hero_arien"}));
        let err = restore(&setup, &log, board(), &catalog, OPTIONS)
            .err()
            .unwrap();
        assert!(
            matches!(&err, ReplayError::Record { kind: k, .. } if k == kind),
            "{err}"
        );
    }
}

/// O frontend responde a um pedido de número com o `id` da opção, que é texto ("3"); o bot e o
/// log do Rust, com o número. As duas formas levam à mesma partida.
#[test]
fn numbers_answered_as_text_replay_the_same() {
    let catalog = catalog();
    let mut as_text = 0;
    for (seed, red, blue) in [
        (11, ["Dodger", "Mrak"], ["Hanu", "Rowenna"]),
        (12, ["Cutter", "Trinkets"], ["Razzle", "Min"]),
        // (O Emmitt fica de fora: a `Table` não joga a segunda carta do planejamento dele.)
        (13, ["Cutter", "Mortimer"], ["Ignatia", "Dodger"]),
    ] {
        let setup = setup(&red, &blue, seed);
        let mut table = Table::new(&setup, &catalog, seed as u64);
        table.play(3000);
        let mut log = table.records.clone();
        for record in &mut log {
            if let Some(n) = record.get("sel").and_then(Value::as_i64) {
                record["sel"] = json!(n.to_string());
                as_text += 1;
            }
        }
        let replayed = restored(&setup, &log, &catalog);
        assert_eq!(
            look(&replayed),
            *table.seen.last().unwrap(),
            "semente {seed}"
        );
    }
    assert!(as_text > 0, "nenhuma partida perguntou um número");
}

/// Um upgrade de bot decidido por outro bot: o Python grava no `hero` quem decidiu
/// (`decision.hero_id`) e a carta vem pelo `sel.hero_id`. O log tem de se refazer igual.
#[test]
fn an_upgrade_logged_by_another_hero_replays() {
    let catalog = catalog();
    let setup = setup(&["Arien", "Wasp"], &["Brogan", "Garrus"], 7);
    let mut table = Table::new(&setup, &catalog, 3);
    let mut upgrade = None;
    for _ in 0..5000 {
        let asked = table
            .rep
            .st
            .request
            .as_ref()
            .is_some_and(|r| r.kind == ReqKind::UpgradePhase);
        let before = table.records.len();
        if !table.step() {
            break;
        }
        if asked && upgrade.is_none() && table.records.len() > before {
            upgrade = Some(before);
        }
        if upgrade.is_some_and(|i| table.records.len() > i + 20) {
            break;
        }
    }
    let i = upgrade.expect("a partida não chegou a um upgrade");
    let owner = table.records[i]["sel"]["hero_id"]
        .as_str()
        .unwrap()
        .to_string();
    let decider = table
        .rep
        .game
        .heroes
        .iter()
        .find(|h| h.id != owner)
        .unwrap()
        .id
        .clone();
    table.records[i]["hero"] = json!(decider);
    let replayed = restored(&setup, &table.records, &catalog);
    assert_eq!(look(&replayed), *table.seen.last().unwrap());
}
