# Proof of concept: a slice of the engine and the meter

Type: prototype
Status: closed

## Question

On a minimal slice of the engine, what is the real gain over Python in the same situation, measured by the criterion of ticket 04? And does the data-oriented design hold up?

The slice has:
- precomputed board;
- compact, copyable state;
- step stack with move, attack and choose;
- 2 simple heroes.

Notes from the libraries research, which the measurement has to answer:
- the network with `ort` or with `tract`, or the arithmetic written by hand, with batches from 1 to 64;
- fixed or dynamic shapes in the batch;
- the `ort` binaries need libc++, which the PC does not have. Confirm, and if so use plan B: dynamically load the official ONNX Runtime.

## Answer

**Closed without being done (07/12/2026):** Jonathan decided to go without a proof of concept (see the go/no-go criterion). The slice becomes the start of the real engine: the skeleton with 2 heroes, measured by the speed benchmark and checked against Python. The network questions (`ort` × `tract` × arithmetic by hand, batches from 1 to 64, fixed or dynamic shapes, libc++) move to the ticket on translation for the network.
