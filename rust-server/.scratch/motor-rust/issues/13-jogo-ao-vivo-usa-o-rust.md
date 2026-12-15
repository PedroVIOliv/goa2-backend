# How live play uses the Rust engine

Type: grilling
Status: closed

## Question

When Pedro decides to switch, how does the live-play server start using Rust: does it stay in Python calling the engine through a bridge, or does it also go to Rust? And what happens to what lives in the server today:
- the rules, such as the initiative tie;
- the 2 accesses to the engine's interior;
- the per-player view and the events for the frontend;
- persistence and replay?

According to the inventory, this answer decides half of the "stays the same" lines. The actual switch is Pedro's decision and is out of scope; here we decide only how it would be.

## Answer

Decided by Jonathan's fundamental rules (07/12/2026, `CLAUDE.md`): the Rust backend replaces the Python backend 100%, server included, and has to work with the main frontend without changing the frontend. There is no bridge to Python. What the frontend expects is in `docs/pesquisa/contrato-frontend.md`. For the initiative tie, the reference's rule stays (only the tied players choose), and the screen defect of the `master` frontend was accepted (`docs/diferencas-de-regra.md`). Undo, rewind and the rest of what is only for live play are on/off per game.
