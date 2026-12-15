# Permanent rules parity check

Type: grilling
Status: open
Blocked by: 01

## Question

How to continuously compare the Rust engine with the reference engine? The positions may come exported from Python, or from Python's tests as the source. How often does the comparison run? What counts as a divergence: the valid moves as a set, the resulting state, the events?

Note from the rule-differences research: the "rehearsal" that cuts empty options from the menu is an approximation, with depths 0, 1 and 2 and a limit of 500 steps. The moves offered depend on it, so the parity check has to cover these edge cases. The scenarios of Python's tests start at rules version 0, unless the test changes the version.

Note from the inventory: the rehearsal depends on a depth kept outside the state and on the signal "did any event come out?", that is, the events are part of the rule. Decide between copying the rehearsal to the letter (depths 0, 1 and 2, cap of 500 steps) or fixing a cleaner rule and recording it as a rule difference.
