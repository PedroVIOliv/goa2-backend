"""Makes the reference (the fork's Python) play rules version 11, production's, in every process that
has this folder first on `PYTHONPATH` (Python imports `sitecustomize` at start-up).

Below version 12 the reference keeps production's charge rule, and its engine still narrows the menus on a
rehearsal (what the Rust does with the bot-only offer filter on). So the bot's recorded games are
"the fork's narrowed menus, production's rules", which is what the Rust bot plays with the filter on.
"""

import goa2.domain.rules_version as rules_version

rules_version.CURRENT_RULES_VERSION = rules_version.TOKENS_BLOCK_HERO_RESPAWN
