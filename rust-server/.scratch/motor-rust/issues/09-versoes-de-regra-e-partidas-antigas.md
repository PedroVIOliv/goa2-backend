# Rule versions and old games

Type: grilling
Status: open
Blocked by: 01

## Question

The reference engine keeps a rules version per game (from 0 to 12). Old games keep the old rule, and four questions were removed without a version, which prevents games recorded before from being redone identically. Hence two questions:
- Does Rust implement all the versions or only the current one?
- Does Rust need to open and redo games and replays recorded by Python? And which ones: those of live play, of the bot, of the tests?

Notes from the inventory:
- The server saves games as JSON with the step stack inside. Does Rust need to open these saves? Inventory recommendation: at switch time, redo the games in progress from the replay.
- The only random draw of the rules happens at game creation (tie-break coin and order of the mines), with Python's Mersenne Twister and an integer or text seed. To redo old games, either Rust copies this generator exactly, or the replay starts recording the result of the draw.

Note from the libraries research: the libraries' generators may change values between versions. To repeat games for a long time, the draws (range, shuffle) have to be written by hand on top of a fixed generator.
