//! A chave de ação: o que a árvore usa para reconhecer "o mesmo lance" em simulações diferentes.
//!
//! Referência: `search/node.py` (`action_key`) e `ismcts/engine.py` (`legal_keys`,
//! `_input_raw_map`). No Python a chave é o valor cru da seleção (o id da carta, o id da unidade,
//! um dicionário de casa virado em tupla, `"SKIP"`); aqui é um tipo pequeno e `Copy`.

use goa2::domain::state::CardId;
use goa2::engine::{Choice, Request, Sel};

/// Um lance da árvore. No planejamento: uma carta da mão ou o "terminei" do herói de duas cartas.
/// Num pedido: uma das opções ou o "SKIP" que o pedido deixa usar.
#[derive(Copy, Clone, Debug, PartialEq)]
pub enum Key {
    /// Uma carta: confirmar no planejamento, ou escolher no pedido (`SELECT_CARD`). No Python as duas
    /// são o mesmo id de carta; a árvore as reconhece como o mesmo lance (um nó alcançado por
    /// caminhos diferentes pode ser planejamento numa simulação e pedido noutra).
    Card(CardId),
    /// Planejamento: o "terminei" (a chave `None` do Python).
    Finish,
    /// Pedido: pular (o `"SKIP"` do Python, que também é a opção `Choice::Skip`, se o pedido a lista).
    Skip,
    /// Pedido: esta opção.
    Sel(Sel),
}

impl Key {
    /// A chave de uma opção do pedido. A opção `Skip` e o "SKIP" de `can_skip` são a mesma chave
    /// (no Python os dois são a cadeia `"SKIP"`), e uma carta é a mesma chave do planejamento.
    pub fn of(option: Sel) -> Key {
        match option {
            Sel::Choice(Choice::Skip) => Key::Skip,
            Sel::Card(card) => Key::Card(card),
            other => Key::Sel(other),
        }
    }

    /// A seleção que o motor recebe para esta chave de pedido (`raw_map.get(key, key)`); `None`
    /// no "terminei" do planejamento.
    pub fn selection(self) -> Option<Sel> {
        match self {
            Key::Sel(sel) => Some(sel),
            Key::Skip => Some(Sel::Choice(Choice::Skip)),
            Key::Card(card) => Some(Sel::Card(card)),
            Key::Finish => None,
        }
    }

    /// É o "PASS" (a chave que a trava trata à parte numa defesa).
    pub fn is_pass(self) -> bool {
        self == Key::Sel(Sel::Choice(Choice::Pass))
    }
}

/// `_input_raw_map(request).keys()`: as chaves do pedido na ordem das opções, sem repetir, com o
/// "SKIP" no fim quando o pedido deixa pular. `out` é limpo antes.
pub fn request_keys(request: &Request, out: &mut Vec<Key>) {
    out.clear();
    for &option in &request.options {
        let key = Key::of(option);
        if !out.contains(&key) {
            out.push(key);
        }
    }
    if request.can_skip && !out.contains(&Key::Skip) {
        out.push(Key::Skip);
    }
}

/// `legal_keys` de uma decisão de planejamento: as cartas da mão na ordem da mão e, na janela da
/// segunda carta, o "terminei". Mão vazia e sem janela: nenhuma (o passe é forçado, sem ramo).
pub fn hand_keys(hand: &[CardId], window: bool, out: &mut Vec<Key>) {
    out.clear();
    out.extend(hand.iter().map(|&c| Key::Card(c)));
    if window {
        out.push(Key::Finish);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use goa2::engine::{Player, ReqKind};

    fn request(options: Vec<Sel>, can_skip: bool) -> Request {
        let mut r = Request::new(ReqKind::SelectNumber, Player::Hero(0), "x", options);
        r.can_skip = can_skip;
        r
    }

    #[test]
    fn skip_option_and_can_skip_are_one_key() {
        let mut keys = Vec::new();
        let r = request(vec![Sel::Int(1), Sel::Choice(Choice::Skip)], true);
        request_keys(&r, &mut keys);
        assert_eq!(keys, [Key::Sel(Sel::Int(1)), Key::Skip]);
    }

    #[test]
    fn repeated_options_collapse_like_the_python_dict() {
        let mut keys = Vec::new();
        let r = request(vec![Sel::Int(2), Sel::Int(1), Sel::Int(2)], false);
        request_keys(&r, &mut keys);
        assert_eq!(keys, [Key::Sel(Sel::Int(2)), Key::Sel(Sel::Int(1))]);
    }

    #[test]
    fn a_card_is_the_same_key_in_planning_and_in_a_request() {
        let mut keys = Vec::new();
        let r = request(vec![Sel::Card(7), Sel::Choice(Choice::Pass)], false);
        request_keys(&r, &mut keys);
        assert_eq!(keys, [Key::Card(7), Key::Sel(Sel::Choice(Choice::Pass))]);
        assert_eq!(Key::Card(7).selection(), Some(Sel::Card(7)));
    }

    #[test]
    fn hand_keys_end_with_finish_in_the_window() {
        let mut keys = Vec::new();
        hand_keys(&[3, 1], true, &mut keys);
        assert_eq!(keys, [Key::Card(3), Key::Card(1), Key::Finish]);
        hand_keys(&[], false, &mut keys);
        assert!(keys.is_empty());
    }
}
