# Where the order of sets changes the result in Python

Type: research
Status: open

## Question

Generation and the parity checks run with `PYTHONHASHSEED=0`, which indicates that the iteration order of some `set` may change the moves offered or the result. Where does this happen in the reference engine? Is it a defect (the order should be defined by the rule) or is it harmless?

The rules parity check needs a deterministic reference. So the answer may require a fix in Python.
