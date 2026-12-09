# Rust libraries for the engine and bot parts

Type: research
Status: resolved
Research: branch `research/bibliotecas-rust`, file `docs/pesquisa/bibliotecas-rust.md`

## Question

Which libraries (crates) to use for each part?
- **Network exported from PyTorch:** compare `ort` (ONNX Runtime), `tract`, `candle` and `tch` on maturity, CPU latency with small batches, Linux x86 and macOS ARM support, license and installation.
- Fixed-size bit sets.
- Lists with no allocation.
- Parallelism.
- Fast, reproducible random draws.
- Performance measurement.
- Reading and writing `.npz`.
- A bridge to Python, in case one is ever needed.

And also: how do fast game engines in Rust (chess, Go, card games with MCTS) organize the state and the copies?

## Answer

Document: [docs/pesquisa/bibliotecas-rust.md](../../../docs/pesquisa/bibliotecas-rust.md) (research of 07/12/2026, branch `research/bibliotecas-rust`, commit `4f2d015`; versions seen on that date).

Recommendations:

| Part | Choice | Alternative |
|---|---|---|
| network | `ort` 2.0.0-rc.15 (ONNX Runtime 1.31), pinned version | `tract` (pure Rust; the proof of concept decides between the two) |
| bit sets | `[u64; 4]` written by hand | — |
| lists with no allocation | `tinyvec` | — |
| parallelism | standard-library threads (`std::thread::scope`) | `rayon` |
| random draw | `rand_pcg` (`Pcg64Mcg`) | — |
| measurement | `criterion`, which keeps a baseline to compare before and after | — |
| `.npz` | `ndarray-npy` | — |
| bridge to Python, if one is ever needed | PyO3 + maturin, at a cost of tens of ns per call | — |

The state is organized as in the fast chess and Go engines: copy and play, bit sets, indices instead of pointers and `enum` for steps. Left out: `candle` (operations of our network are missing), `tch` (129 MB and deprecated TorchScript), `fixedbitset` and `smallvec`.

Risks and where they went:
- **The network does not export as it is.** The message layer builds a loop that depends on the data (`torch.unique(...).tolist()`), and the exporter does not capture that. Checked in `src/automata/models/shared_encoder/model.py`. The fix keeps the math, but touches the Python model of `ludoroo-ai`. Noted in ticket 05.
- **Nobody publishes latency for a network of our size.** Fixed or dynamic shapes, `ort`, `tract` or arithmetic by hand: only measurement decides. Noted in ticket 06.
- **The `ort` binaries need libc++, which the PC does not have** (checked: only libstdc++). Plan B is to load the official ONNX Runtime dynamically. Noted in ticket 06.
- **Random draw outside the state.** According to the inventory, the rules only draw at game creation, so the search's generator can stay outside the state.
- **Games reproducible for a long time** require writing the draws on top of the generator by hand, because libraries change values between versions. Noted in ticket 09.
