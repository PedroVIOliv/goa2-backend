# Rule differences between the original Python and the reference

Type: research
Status: resolved
Research: branch `research/diferencas-de-regra`, file `docs/diferencas-de-regra.md`

## Question

What rule and menu changes does the reference engine (`ludoroo-ai`) have in relation to the original Python (`upstream/main`)?

For each one: how it is in the original Python, how we did it, why and in which commit. Only rule and menu go in, nothing structural or about speed. The result is the document `docs/diferencas-de-regra.md`, which Rust follows.

## Answer

Document: [docs/diferencas-de-regra.md](../../../docs/diferencas-de-regra.md) (research of 07/12/2026, branch `research/diferencas-de-regra`, commit `c92eec8`). The comparison uses the original Python as it was at the last fetch, on 28/11/2026, and `ludoroo-ai` at `dc95744`.

There are **12 differences**:
- **3 rule ones:**
  - initiative tie: only the tied players choose; this rule lives in the server, not in the engine;
  - charges of Brogan, Garrus and Cutter: the destination needs an enemy that the action can affect; it is **rules version 12**, against audit 1.4 of the original Python;
  - NebKher laughs without the game asking.
- **7 menu ones:** options that would do nothing are no longer offered. A "rehearsal" on a copy of the game tests each attack, skill, spell, "choose one", repeat, re-run and fast travel before offering it. Also included is the redone minion request at respawn.
- **2 format ones,** with no effect on the game: the mark "revealed to whoever chooses" (rule A) and the numeric answer on the mines path.

The engine has **rule versions per game** (`rules_version`, from 0 to 12). Versions 1 to 11 come from the original Python; only 12 is ours. Rust follows the reference, including version 12.

Questions this opened:
- They became tickets: [Rule versions and old games](09-versoes-de-regra-e-partidas-antigas.md) and [Answers outside the offer](10-respostas-fora-da-oferta.md).
- It was noted in ticket 08: the rehearsal is an approximation, with depths 0, 1 and 2 and a limit of 500 steps, and the parity check has to cover its edge cases.
- It was noted in the fog: rules that live in the server.
- Left to agree with the original Python, outside this map: the numbering of version 12 may collide with a future version 12 over there, and NebKher's laughter has no conversation record.
