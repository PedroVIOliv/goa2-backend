# How a card is written in Rust

Type: grilling
Status: open
Blocked by: 01

## Question

What is the way to write a card effect in Rust that makes translating a card from Python almost mechanical (same blocks and step names) and is readable by someone who does not master Rust? The ticket closes with an example shown to Pedro.

Note from the inventory: the rule of thumb reads the cards' recipe (the target and range filters of each effect) to judge moves. If the effect becomes compiled code, the recipe still has to be readable. Today 82% of the effects are a fixed recipe and none defines its own step or filter.
