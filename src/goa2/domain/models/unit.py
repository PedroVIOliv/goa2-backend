from __future__ import annotations

from collections.abc import Sequence
from typing import TYPE_CHECKING, Literal, TypeGuard

from pydantic import Field

from .base import BoardEntity
from .card import Card
from .enums import CardState, CardTier, MinionType, RuneType, StatType, TeamColor
from .marker import Marker
from .spell import SpellCard

if TYPE_CHECKING:
    from .team import Team


class Unit(BoardEntity):
    """Common base for Heroes and Minions."""

    team: TeamColor | None = None
    markers: list[Marker] = Field(default_factory=list)


class HeroPiece(Unit):
    """One board piece of a multi-piece hero (e.g. Razzle).

    Multi-piece heroes never appear in entity_locations themselves; only their
    pieces do. Player-level state (hand, gold, markers, turn) stays on the
    owning Hero — resolve it via state.get_hero(piece.id).
    """

    entity_kind: Literal["hero_piece"] = "hero_piece"
    owner_hero_id: str


class Hero(Unit):
    """
    Represents a specific Hero instance in the game.
    Contains both static identity (ID, Name, Class) AND dynamic state (Level, Gold, Hand).
    This object lives inside GameState.
    """

    name: str
    title: str | None = None

    deck: list[Card]
    spells: list[SpellCard] = Field(
        default_factory=list,
        description="Master list of cards in this hero's separate spellbook lifecycle.",
    )
    hand: list[Card] = Field(default_factory=list)
    played_cards: list[Card | None] = Field(
        default_factory=list,
        description="Resolved cards in fixed positions (turn N at index N-1, None if card was removed)",
    )
    current_turn_card: Card | None = Field(
        default=None, description="The card played for the current turn (Unresolved)"
    )
    extra_turn_card: Card | None = Field(
        default=None,
        description="Second revealed card when two were played this turn "
        "(Emmitt's ultimate); one of the two is retrieved before resolution",
    )
    resolved_turn_count: int = Field(
        default=0,
        description="Number of completed turn slots this round, including empty slots",
    )

    discard_pile: list[Card] = Field(default_factory=list)
    level: int = 1
    gold: int = 0
    items: dict[StatType, int] = Field(default_factory=dict)  # Items (Passive Stat Bonuses)
    rune_slots: dict[int, RuneType] = Field(
        default_factory=dict,
        description="Snorri's rune slots (keys 1-4). Persistent, public to all viewers.",
    )
    wish_cast_count: int = Field(
        default=0,
        ge=0,
        description="Persistent per-caster progress toward Gydion's Wish victory.",
    )
    ultimate_card: Card | None = Field(
        default=None,
        description="Ultimate (Purple/Tier IV) card. Active when level >= 8.",
    )
    team_obj: Team | None = Field(default=None, exclude=True)  # Circular reference to parent Team

    piece_supply: int = Field(
        default=0,
        description="Total board pieces for multi-piece heroes (e.g. Razzle: 4). "
        "0 = the hero itself is its board piece (all normal heroes).",
    )

    @property
    def is_multi_piece(self) -> bool:
        return self.piece_supply > 0

    @property
    def spellbook(self) -> list[SpellCard]:
        """Prepared, hidden spells currently available to cast."""
        return [spell for spell in self.spells if spell.state == CardState.SPELLBOOK]

    @property
    def cast_spells(self) -> list[SpellCard]:
        """Faceup spells currently outside the spellbook."""
        return [spell for spell in self.spells if spell.state == CardState.OUTSIDE_SPELLBOOK]

    @staticmethod
    def _ensure_normal_card(card: Card) -> None:
        if isinstance(card, SpellCard):
            raise ValueError("Spell cards cannot enter the normal card lifecycle.")

    def get_effective_initiative(self) -> int:
        """
        Calculates total initiative for the current turn.
        Formula: Card Base + Items[INITIATIVE] + (Future: Modifiers)
        """
        if not self.current_turn_card:
            return 0

        val = self.current_turn_card.current_initiative
        val += self.items.get(StatType.INITIATIVE, 0)
        return val

    def play_card(self, card: Card):
        """
        Moves a card from Hand to 'Played' state (Facedown/Unresolved).
        This marks the card as committed for the turn.
        """
        self._ensure_normal_card(card)
        if card not in self.hand:
            raise ValueError(f"Card {card.id} is not in hand.")

        self.hand.remove(card)
        card.state = CardState.UNRESOLVED
        card.is_facedown = True
        card.played_this_round = True

        # Set as current unresolved card.
        # It moves to 'played_cards' (Resolved slots) only after turn completion.
        self.current_turn_card = card

    def unplay_card(self, card: Card):
        """
        Reverse of play_card: return a committed (facedown, unresolved) card
        to hand during Planning. The caller manages current_turn_card — for a
        two-card hero it must be restored to the first commit, not cleared.
        """
        self._ensure_normal_card(card)
        card.state = CardState.HAND
        card.is_facedown = False
        card.played_this_round = False
        self.hand.append(card)

    def card_in_turn_slot(self, turn_number: int) -> Card | None:
        """Resolved card in a one-based round turn slot, or None if empty."""
        position = turn_number - 1
        if 0 <= position < len(self.played_cards):
            return self.played_cards[position]
        return None

    def resolve_current_card(self, *, turn_number: int | None = None):
        """Complete a fixed turn slot, even if its card has already left play.

        Engine callers supply the game turn. Repeating completion after defeat
        is harmless and preserves the card already in that slot. The no-argument
        form retains sequential card resolution for standalone model callers.
        """
        if turn_number is None:
            if self.current_turn_card is None:
                return
            turn_number = self.resolved_turn_count + 1
        if turn_number < 1:
            raise ValueError("Turn slots are one-based.")
        position = turn_number - 1
        while len(self.played_cards) <= position:
            self.played_cards.append(None)
        if self.current_turn_card:
            self.current_turn_card.state = CardState.RESOLVED
            self.played_cards[position] = self.current_turn_card
            self.current_turn_card = None
        self.resolved_turn_count = max(self.resolved_turn_count, turn_number)

    def discard_card(self, card: Card, from_hand: bool = True):
        """
        Moves a card to the discard pile.
        Default: From Hand (per rules).
        """
        self._ensure_normal_card(card)
        if from_hand:
            if card not in self.hand:
                raise ValueError(f"Cannot discard {card.id} from hand (not found).")
            self.hand.remove(card)
        else:
            if self.current_turn_card == card:
                self.current_turn_card = None
            elif card in self.played_cards:
                # Set position to None instead of removing
                idx = self.played_cards.index(card)
                self.played_cards[idx] = None

        card.state = CardState.DISCARD
        card.is_facedown = False  # Open information
        self.discard_pile.append(card)

    @property
    def tucked_cards(self) -> list[Card]:
        """Cards still in the deck or equipped as items (`deck` lists every card)."""
        in_play = (*self.hand, *self.discard_pile, self.current_turn_card, *self.played_cards)
        held = {c.id for c in in_play if c is not None}
        tucked = (CardState.DECK, CardState.ITEM)
        return [c for c in self.deck if c.state in tucked and c.id not in held]

    def _find_place(self, card: Card) -> tuple[str, int] | None:
        """The field holding a card and its index there; None for a deck or item card."""
        places: dict[str, Sequence[Card | None]] = {
            "hand": self.hand,
            "discard_pile": self.discard_pile,
            "current_turn_card": [self.current_turn_card],
            "played_cards": self.played_cards,
        }
        for field, cards in places.items():
            for index, held in enumerate(cards):
                if held is not None and held.id == card.id:
                    return field, index
        if any(held.id == card.id for held in self.tucked_cards):
            return None
        raise ValueError(f"Card {card.id} not found.")

    def _put_in_place(self, place: tuple[str, int] | None, card: Card) -> None:
        if place is None:
            return
        field, index = place
        if field == "current_turn_card":
            self.current_turn_card = card
        else:
            getattr(self, field)[index] = card

    def swap_cards(self, card_a: Card, card_b: Card):
        """
        Two cards trade places, wherever each one is (Hand, Resolved Slots, Unresolved Slot,
        Discard, Deck, Items), along with their State, Facedown status, and lifecycle flags.
        A card that lands in the deck or the items is faceup and unplayed.
        """

        self._ensure_normal_card(card_a)
        self._ensure_normal_card(card_b)

        place_a = self._find_place(card_a)
        place_b = self._find_place(card_b)
        self._put_in_place(place_a, card_b)
        self._put_in_place(place_b, card_a)

        card_a.state, card_b.state = card_b.state, card_a.state
        card_a.is_facedown, card_b.is_facedown = card_b.is_facedown, card_a.is_facedown
        card_a.played_this_round, card_b.played_this_round = (
            card_b.played_this_round,
            card_a.played_this_round,
        )
        for card, new_place in ((card_a, place_b), (card_b, place_a)):
            if new_place is None:
                card.is_facedown = False
                card.played_this_round = False

    def retrieve_cards(self):
        """
        End of Round: Return Resolved and Discarded cards to hand.
        Resets card states and lifecycle flags.
        Clears played_cards and resets resolved_turn_count.
        """
        # Collect non-None cards from played_cards, plus discard and current
        cards_to_return = [c for c in self.played_cards if c is not None]
        cards_to_return.extend(self.discard_pile)
        if self.current_turn_card:
            cards_to_return.append(self.current_turn_card)

        for card in cards_to_return:
            card.is_facedown = False
            card.played_this_round = False  # Reset lifecycle flag
            self.return_card_to_hand(card)

        # Clear played_cards and reset counter for next round
        self.played_cards.clear()
        self.resolved_turn_count = 0

    def return_card_to_hand(self, card: Card):
        """
        Returns a card to the hand.
        """
        self._ensure_normal_card(card)
        if card in self.hand:
            raise ValueError(f"Card {card.id} is already in hand.")
        card.state = CardState.HAND
        card.is_facedown = False
        self.hand.append(card)

        # Set played_cards position to None instead of removing
        for idx, c in enumerate(self.played_cards):
            if c == card:
                self.played_cards[idx] = None
                break

        if card in self.discard_pile:
            self.discard_pile.remove(card)
        if card == self.current_turn_card:
            self.current_turn_card = None

    def return_card_to_deck(self, card: Card):
        """
        Returns a card to the deck.
        """
        self._ensure_normal_card(card)
        if card in self.deck:
            raise ValueError(f"Card {card.id} is already in deck.")
        card.state = CardState.DECK
        card.is_facedown = False
        self.deck.append(card)

    def initialize_state(self):
        """
        Initializes the dynamic state of the hero for a new game.
        - Populates hand with Untiered and Tier I cards from the deck.
        - Sets up draw/discard piles if necessary.
        """
        self.hand = []
        for c in self.deck:
            starts_in_hand = (
                c.tier == CardTier.UNTIERED or c.tier == CardTier.I
            ) and not c.starts_in_deck
            if starts_in_hand:
                c.state = CardState.HAND
                # A card in hand is never "facedown": the flag marks hidden
                # information in play areas (committed / Bushido's swaps), and a
                # card leaving hand takes its face from wherever it lands.
                c.is_facedown = False
                self.hand.append(c)
            else:
                c.state = CardState.DECK

        # In the future, we might want to separate 'deck' (all cards) from 'active_deck'
        # For now, this satisfies the requirement to initialize the hand.


class Minion(Unit):
    """
    A Minion unit.
    """

    type: MinionType

    # Lane this minion is bound to, per the rules: minions respawn in (and are
    # returned to) the Battle Zone of the lane they originally spawned in.
    # Matches DEFAULT_LANE_ID on single-lane maps.
    lane_id: str = "lane_1"

    @property
    def value(self) -> int:
        return 4 if self.type == MinionType.HEAVY else 2

    @property
    def is_heavy(self) -> bool:
        return self.type == MinionType.HEAVY


def is_hero_unit(entity: object) -> TypeGuard[Hero | HeroPiece]:
    """True for a hero's board-level presence: a Hero or one of its HeroPieces.

    Board-positional logic (targeting, auras, terrain rules, adjacency,
    "each enemy hero" effects) must use this instead of isinstance(x, Hero)
    so multi-piece heroes are treated as hero units on the board.
    """
    return isinstance(entity, (Hero, HeroPiece))
