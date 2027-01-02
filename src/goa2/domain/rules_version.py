# A game keeps the rules version it was created under for its whole life.
# Rewinds and replays rebuild a game by re-running its recorded decisions, so a
# rule change that alters which decisions the engine asks for must be gated on
# this version; otherwise games started before the change can no longer rebuild.
# Saves and replay logs written before versioning existed are version 0.

REPERFORM_OFFERS_REPLACEMENT = 1  # Fast Travel / Clear may replace a re-performed primary
ATTACK_IMMUNITY_COVERS_WHOLE_ACTION = 2  # Attack immunity covers every effect of the attack
HURRY_UP_INITIATIVE_OVERRIDE = 3  # Hurry Up! overrides Initiative only while the card is unresolved
TARGET_DEFEAT_LOG = 4  # "if the target is (not) defeated" reads the defeat log, not block_succeeded
EMPTY_MEANS_NOT_OBSTACLE = 5  # a space that counts as an obstacle for the performer is not empty
TOKENS_CANNOT_CROSS_MINES = 6  # mines are passable only for units, not a moved token like Pyro
THIS_TURN_OUTLASTS_END_OF_TURN = 7  # "this turn" effects apply during end-of-turn triggers
SIGILS_BIRD_SINGLE_TARGET_PROMPT = 8  # Rune Sigils' bird offers adjacent units and minions together
ROLLING_STONE_SKIPS_DENIED_SPACES = 9  # Rolling Stone's budget skips spaces that count as obstacles

SHARED_ACTION_LIFECYCLE = 10  # forced moves and hand-built repeats are full actions
TOKENS_BLOCK_HERO_RESPAWN = 11  # a token blocks hero respawn; only minions clear it
CARD_LOCATION_RULES = 12  # a card in hand starts no effect; only this turn's discards come back
CARD_TEXT_FAST_TRAVEL = 13  # a ban on movement actions does not stop a card's own fast travel

CURRENT_RULES_VERSION = CARD_TEXT_FAST_TRAVEL
