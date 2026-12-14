# Translation of the position for the network

Type: grilling
Status: closed

## Question

Should Rust produce exactly the same network inputs as today's Python translation, so that h3-b and its successors work directly and the lineage continues? Or a new format, with retraining from scratch?

Note from the libraries research: the current network does not export to ONNX as it is. The message layer (`_MessageLayer`, in `src/automata/models/shared_encoder/model.py` of the reference) builds a loop that depends on the data, with `torch.unique(...).tolist()` and boolean masks, and the exporter does not capture that. The fix is to walk the schema's fixed pairs with a mask: same math, but it is a change to the Python model, and afterwards it is necessary to check that PyTorch and ONNX give the same result. Decide who does it and when.

Coming from the proof of concept (closed without being done on 07/12), to be measured when the network enters Rust:
- the network with `ort` or with `tract`, or the arithmetic written by hand, with batches from 1 to 64;
- fixed or dynamic shapes in the batch;
- the `ort` binaries need libc++, which the PC does not have (checked). Plan B: dynamically load the official ONNX Runtime.

## Answer

Decided by Jonathan on 07/12/2026, with the bot design (`docs/pesquisa/bot-no-rust.md`, section 7):
- the translation is the same as today, bit for bit: h3-b and its successors work directly, and it can be checked against Python;
- the network runs with the arithmetic written by hand in Rust, the same on the three machines. The Python model is not touched and nothing is installed. `ort` and `tract` are out, because they would require fixing the model (`torch.export` fails at `model.py:159`);
- the bot's random draw is Python's (same generator, same order), so the parity check can demand identical moves;
- the first port covers only the production path;
- on the Raspberry Pi the server and the live bots run, with a 200 MB cap, no generation;
- the graphics card in generation is postponed until the network takes more than half the time in Rust.
