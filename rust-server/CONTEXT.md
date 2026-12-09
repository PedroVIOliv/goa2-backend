# GoA2 Engine in Rust

Rules engine for Guards of Atlantis II in Rust, built to replace the Python engine with the same rules and much more speed for the bots.

## Language

### Engines

**Reference engine**:
The Python engine of the `ludoroo-ai` branch: the original Python plus our rule differences. It is the one Rust copies.
_Avoid_: bot engine, fork engine

**Original Python**:
The Python engine of the `main` branch of Pedro's repository.
_Avoid_: Pedro's engine, upstream

**Rule difference**:
A rule or menu behavior in which the reference engine differs from the original Python. A structural or speed change is not a rule difference.

**Rules parity check**:
The continuous verification that the Rust engine and the reference engine offer the same moves and reach the same results.
_Avoid_: parity (alone), differential test

### Bot

**Hot part of the bot**:
What runs on every move while games are generated: the search, the rule of thumb and the translation of the position for the network.

**Rule of thumb**:
The bot made of hand-written rules, which plays without a network and serves as the base for the search.
_Avoid_: heuristic (alone), old bot
