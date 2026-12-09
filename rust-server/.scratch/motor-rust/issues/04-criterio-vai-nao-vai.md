# Go/no-go criterion

Type: grilling
Status: closed

## Question

What gain does the proof of concept have to show to be worth writing the complete engine?
- Measured in what: random games per second, hybrid simulations per second, state copies?
- In which situations?
- Against which Python (same machine, same cores)?

## Answer

**Jonathan's decision (07/12/2026): go, without a proof of concept.** "Forget the proof of concept, let's get to what matters."

What was left of the conversation becomes the **project's speed benchmark**, measured at each stage, with no gate (there is no go/no-go band):
- **what is measured:** random games per second, on one core. Both engines play the same heroes, with the same seed, choosing at random among the legal options (Python already has `src/automata/agents/random_agent.py`). Different moves void the measurement. Separate diagnostic: the cost of copying the state, listing the options and applying a choice;
- **against whom:** today's Python as it is (`ludoroo-ai` at the day's commit, Python 3.14, all current optimizations), on the PC, one free physical core for each side, one at a time (cpu 5, with its twin 13 empty; generation stays on cpus 0-3,8-11). Core against core, no threads; extra gain from threads is a bonus. The Mac only checks that it builds and that the gain is of the same order.
- **fair test:** the Rust side is only comparable when it has the complete skeleton (turn structure, rehearsal, events, auras, validation); with less, the number misleads in Rust's favor.
